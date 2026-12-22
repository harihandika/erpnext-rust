"""Collect the raw material for the work plan from the ERPNext source tree.

Usage: python -I collect_tasks.py <erpnext_repo_root> <survey_json> <out_json>

Output per item: DocType test/JS size and ledger postings, engine files (non-DocType Python),
reports, document mapping functions (get_mapped_doc), whitelisted API functions, scheduler jobs
and doc_events handlers.
"""
import ast
import json
import os
import sys

root, survey_path, out_path = sys.argv[1:4]
app = os.path.join(root, "erpnext")
S = json.load(open(survey_path, encoding="utf-8"))
dts = S["doctypes"]
mods = S["modules"]
folder_to_mod = {v["folder"]: k for k, v in mods.items()}


def scrub(n):
    return n.replace(" ", "_").replace("-", "_").lower()


def loc(p):
    try:
        with open(p, encoding="utf-8", errors="ignore") as f:
            return sum(1 for _ in f)
    except OSError:
        return 0


def rel(p):
    return os.path.relpath(p, root).replace("\\", "/")


def is_test(path):
    p = path.replace("\\", "/")
    return os.path.basename(p).startswith("test_") or "/tests/" in p


def parse(path):
    try:
        with open(path, encoding="utf-8", errors="ignore") as f:
            return ast.parse(f.read())
    except SyntaxError:
        return None


def decorated_whitelist(fn):
    for d in fn.decorator_list:
        src = ast.unparse(d)
        if "whitelist" in src:
            return True
    return False


def mapping_info(fn):
    """Return (source, target) if fn calls get_mapped_doc with a literal table map."""
    for node in ast.walk(fn):
        if isinstance(node, ast.Call):
            name = node.func.attr if isinstance(node.func, ast.Attribute) else getattr(node.func, "id", "")
            if name != "get_mapped_doc":
                continue
            src = tgt = None
            if node.args and isinstance(node.args[0], ast.Constant) and isinstance(node.args[0].value, str):
                src = node.args[0].value
            if len(node.args) > 2 and isinstance(node.args[2], ast.Dict):
                for k, v in zip(node.args[2].keys, node.args[2].values):
                    if isinstance(k, ast.Constant) and isinstance(v, ast.Dict):
                        src = src or k.value
                        for kk, vv in zip(v.keys, v.values):
                            if isinstance(kk, ast.Constant) and kk.value == "doctype" and isinstance(vv, ast.Constant):
                                tgt = vv.value
                                break
                        break
            return src, tgt
    return None


def functions_in(tree):
    """Module-level and class-level function defs (whitelisted methods may sit on classes)."""
    for node in tree.body:
        if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)):
            yield node
        elif isinstance(node, ast.ClassDef):
            for sub in node.body:
                if isinstance(sub, (ast.FunctionDef, ast.AsyncFunctionDef)):
                    yield sub


doctype_info = {}
controller_paths = set()
for name, d in dts.items():
    folder = mods.get(d["module"], {}).get("folder")
    if not folder:
        continue
    dt_dir = os.path.join(app, folder, "doctype", scrub(name))
    if not os.path.isdir(dt_dir):
        continue
    py = os.path.join(dt_dir, scrub(name) + ".py")
    controller_paths.add(os.path.normcase(py))
    txt = ""
    if os.path.exists(py):
        with open(py, encoding="utf-8", errors="ignore") as f:
            txt = f.read()
    tests = js = 0
    for fn in os.listdir(dt_dir):
        p = os.path.join(dt_dir, fn)
        if fn.startswith("test_") and fn.endswith(".py"):
            tests += loc(p)
        elif fn.endswith((".js", ".ts")) and not fn.startswith("test_"):
            js += loc(p)
    doctype_info[name] = {
        "path": rel(dt_dir),
        "test_loc": tests,
        "js_loc": js,
        "posts_gl": "make_gl_entries" in txt or "get_gl_entries" in txt,
        "posts_stock": "make_sl_entries" in txt or "update_stock_ledger" in txt,
        "uses_status_updater": "status_updater" in txt or "update_prevdoc_status" in txt or "update_qty" in txt,
    }

engines, reports, mappings, apis = [], [], [], []
for top in sorted(os.listdir(app)):
    tp = os.path.join(app, top)
    if not os.path.isdir(tp) or top in ("patches", "locale", "public", "templates", "www", "tests"):
        continue
    owner = folder_to_mod.get(top) or ("controllers" if top == "controllers" else top)
    for dirpath, dirnames, filenames in os.walk(tp):
        dirnames[:] = [d for d in dirnames if d not in ("node_modules", "__pycache__")]
        parts = rel(dirpath).split("/")
        in_report = "report" in parts
        for fn in filenames:
            if not fn.endswith(".py") or fn == "__init__.py":
                continue
            p = os.path.join(dirpath, fn)
            if is_test(p):
                continue
            tree = parse(p)
            if tree is None:
                continue
            r = rel(p)
            for f in functions_in(tree):
                mi = mapping_info(f)
                if mi:
                    mappings.append({"owner": owner, "file": r, "func": f.name, "source": mi[0], "target": mi[1],
                                     "whitelisted": decorated_whitelist(f)})
                elif decorated_whitelist(f):
                    apis.append({"owner": owner, "file": r, "func": f.name})
            if in_report:
                continue
            if os.path.normcase(p) in controller_paths:
                continue
            engines.append({"owner": owner, "file": r, "loc": loc(p)})

    rep_dir = os.path.join(tp, "report")
    if os.path.isdir(rep_dir):
        for rname in sorted(os.listdir(rep_dir)):
            rd = os.path.join(rep_dir, rname)
            jf = os.path.join(rd, rname + ".json")
            if not os.path.exists(jf):
                continue
            meta = json.load(open(jf, encoding="utf-8"))
            if meta.get("doctype") != "Report":
                continue
            reports.append({
                "owner": owner, "name": meta.get("name"), "type": meta.get("report_type"),
                "ref_doctype": meta.get("ref_doctype"), "path": rel(rd),
                "py_loc": loc(os.path.join(rd, rname + ".py")),
                "js_loc": loc(os.path.join(rd, rname + ".js")),
                "test_loc": sum(loc(os.path.join(rd, f)) for f in os.listdir(rd) if f.startswith("test_")),
            })

# utilities/transaction_base.py belongs with the controllers
for e in engines:
    if e["file"].endswith("utilities/transaction_base.py"):
        e["owner"] = "controllers"

# hooks: scheduler_events and doc_events
hooks = parse(os.path.join(app, "hooks.py"))
jobs, doc_events = [], []
for node in hooks.body:
    if not isinstance(node, ast.Assign) or not isinstance(node.targets[0], ast.Name):
        continue
    tname = node.targets[0].id
    if tname == "scheduler_events" and isinstance(node.value, ast.Dict):
        for k, v in zip(node.value.keys, node.value.values):
            freq = k.value if isinstance(k, ast.Constant) else ast.unparse(k)
            if isinstance(v, ast.Dict):  # cron
                for kk, vv in zip(v.keys, v.values):
                    for h in ast.walk(vv):
                        if isinstance(h, ast.Constant) and isinstance(h.value, str) and h.value.startswith("erpnext."):
                            jobs.append({"freq": f"cron {kk.value}", "handler": h.value})
            else:
                for h in ast.walk(v):
                    if isinstance(h, ast.Constant) and isinstance(h.value, str) and h.value.startswith("erpnext."):
                        jobs.append({"freq": freq, "handler": h.value})
    elif tname == "doc_events" and isinstance(node.value, ast.Dict):
        for k, v in zip(node.value.keys, node.value.values):
            key = k.value if isinstance(k, ast.Constant) else ast.unparse(k)
            if not isinstance(v, ast.Dict):
                continue
            for ek, ev in zip(v.keys, v.values):
                event = ek.value if isinstance(ek, ast.Constant) else ast.unparse(ek)
                for h in ast.walk(ev):
                    if isinstance(h, ast.Constant) and isinstance(h.value, str) and h.value.startswith("erpnext."):
                        doc_events.append({"doctype": key, "event": event, "handler": h.value})


def owner_of_handler(h):
    seg = h.split(".")[1]
    return folder_to_mod.get(seg) or ("controllers" if seg == "controllers" else seg)


for j in jobs:
    j["owner"] = owner_of_handler(j["handler"])
for d in doc_events:
    d["owner"] = owner_of_handler(d["handler"])

# module-level tests folders (erpnext/<module>/tests)
module_tests = {}
for m, s in mods.items():
    td = os.path.join(app, s["folder"], "tests")
    if os.path.isdir(td):
        module_tests[m] = sum(loc(os.path.join(dp, f)) for dp, _, fs in os.walk(td) for f in fs if f.endswith(".py"))

out = {"doctype_info": doctype_info, "engines": engines, "reports": reports, "mappings": mappings,
       "apis": apis, "jobs": jobs, "doc_events": doc_events, "module_tests": module_tests}
with open(out_path, "w", encoding="utf-8") as f:
    json.dump(out, f, indent=1, ensure_ascii=False)
print({k: len(v) for k, v in out.items()})
