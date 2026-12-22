"""Survey ERPNext modules: doctypes, reports, code size, cross-module dependencies.

Usage: python -I analyze_erpnext.py <erpnext_repo_root> <out_json>
"""
import json
import os
import re
import sys
from collections import Counter, defaultdict

root = sys.argv[1]
out_path = sys.argv[2]
app = os.path.join(root, "erpnext")

with open(os.path.join(app, "modules.txt"), encoding="utf-8") as f:
    modules = [m.strip() for m in f if m.strip()]


def scrub(name):
    return name.lower().replace(" ", "_").replace("-", "_")


mod_dirs = {m: scrub(m) for m in modules}
dir_to_mod = {v: k for k, v in mod_dirs.items()}

doctypes = {}  # name -> info
reports = defaultdict(list)
pages = defaultdict(list)
workspaces = defaultdict(list)

for dirpath, dirnames, filenames in os.walk(app):
    dirnames[:] = [d for d in dirnames if d not in ("node_modules", "locale", "__pycache__")]
    parent = os.path.basename(os.path.dirname(dirpath))
    base = os.path.basename(dirpath)
    jf = base + ".json"
    if jf not in filenames or parent not in ("doctype", "report", "page", "workspace"):
        continue
    try:
        with open(os.path.join(dirpath, jf), encoding="utf-8") as f:
            data = json.load(f)
    except Exception:
        continue
    kind = data.get("doctype")
    module = data.get("module")
    if kind == "DocType" and parent == "doctype":
        fields = data.get("fields", [])
        links = sorted({fl.get("options") for fl in fields if fl.get("fieldtype") == "Link" and fl.get("options")})
        tables = sorted({fl.get("options") for fl in fields if fl.get("fieldtype") in ("Table", "Table MultiSelect") and fl.get("options")})
        py = os.path.join(dirpath, base + ".py")
        py_loc = 0
        if os.path.exists(py):
            with open(py, encoding="utf-8", errors="ignore") as f:
                py_loc = sum(1 for _ in f)
        doctypes[data["name"]] = {
            "module": module,
            "istable": bool(data.get("istable")),
            "submittable": bool(data.get("is_submittable")),
            "single": bool(data.get("issingle")),
            "tree": bool(data.get("is_tree")),
            "fields": len(fields),
            "links": links,
            "tables": tables,
            "py_loc": py_loc,
        }
    elif kind == "Report" and parent == "report":
        reports[module].append({"name": data.get("name"), "type": data.get("report_type"), "ref": data.get("ref_doctype")})
    elif kind == "Page" and parent == "page":
        pages[module].append(data.get("name"))
    elif kind == "Workspace" and parent == "workspace":
        workspaces[module].append(data.get("name"))

# Code size + imports per top-level folder
import_re = re.compile(r"^\s*(?:from|import)\s+erpnext\.(\w+)", re.M)
frappe_imports = re.compile(r"^\s*(?:from|import)\s+frappe(?:\.(\w+))?", re.M)
code = defaultdict(lambda: Counter())
imports = defaultdict(Counter)
frappe_use = defaultdict(Counter)

for top in os.listdir(app):
    tp = os.path.join(app, top)
    if not os.path.isdir(tp) or top in ("locale", "public", "templates", "www", "patches"):
        continue
    for dirpath, dirnames, filenames in os.walk(tp):
        dirnames[:] = [d for d in dirnames if d not in ("node_modules", "__pycache__")]
        for fn in filenames:
            p = os.path.join(dirpath, fn)
            ext = os.path.splitext(fn)[1]
            if ext not in (".py", ".js", ".ts", ".vue", ".html"):
                continue
            with open(p, encoding="utf-8", errors="ignore") as f:
                txt = f.read()
            loc = txt.count("\n")
            is_test = fn.startswith("test_") or "/tests/" in p.replace("\\", "/")
            key = ext + ("_test" if is_test else "")
            code[top][key] += loc
            if ext == ".py":
                code[top]["sql"] += txt.count("frappe.db.sql(")
                code[top]["qb"] += txt.count("frappe.qb")
                code[top]["whitelist"] += txt.count("@frappe.whitelist")
                code[top]["hooks_enqueue"] += txt.count("frappe.enqueue(")
                if not is_test:
                    for m in import_re.findall(txt):
                        if m != top:
                            imports[top][m] += 1
                    for m in frappe_imports.findall(txt):
                        frappe_use[top][m or "frappe"] += 1

# Link graph across modules
link_deps = defaultdict(Counter)
for name, d in doctypes.items():
    src = d["module"]
    for target in d["links"] + d["tables"]:
        t = doctypes.get(target)
        tmod = t["module"] if t else "frappe/core"
        if tmod != src:
            link_deps[src][tmod] += 1

summary = {}
for m in modules + ["(none)"]:
    dts = {k: v for k, v in doctypes.items() if v["module"] == m}
    if m == "(none)" and not dts:
        continue
    d = mod_dirs.get(m, "")
    summary[m] = {
        "folder": d,
        "doctypes_total": len(dts),
        "child_tables": sum(1 for v in dts.values() if v["istable"]),
        "submittable": sorted(k for k, v in dts.items() if v["submittable"]),
        "singles": sorted(k for k, v in dts.items() if v["single"]),
        "trees": sorted(k for k, v in dts.items() if v["tree"]),
        "masters": sorted(k for k, v in dts.items() if not (v["istable"] or v["submittable"] or v["single"])),
        "biggest_controllers": sorted(((k, v["py_loc"]) for k, v in dts.items()), key=lambda x: -x[1])[:12],
        "reports": sorted(reports.get(m, []), key=lambda r: r["name"] or ""),
        "pages": pages.get(m, []),
        "workspaces": workspaces.get(m, []),
        "code": dict(code.get(d, {})),
        "imports_from": dict(imports.get(d, Counter()).most_common()),
        "link_deps": dict(link_deps.get(m, Counter()).most_common()),
        "frappe_api": dict(frappe_use.get(d, Counter()).most_common(12)),
    }

shared = {k: {"code": dict(code[k]), "imports_from": dict(imports[k].most_common())}
          for k in code if k not in dir_to_mod}

with open(out_path, "w", encoding="utf-8") as f:
    json.dump({"modules": summary, "shared_folders": shared, "doctype_count": len(doctypes),
               "doctypes": doctypes}, f, indent=1)

# Short console summary
print(f"{'module':22} {'DT':>4} {'child':>5} {'subm':>4} {'rep':>4} {'py':>7} {'py_test':>7} {'js':>6} {'sql':>4} {'api':>4}")
for m, s in summary.items():
    c = s["code"]
    print(f"{m:22} {s['doctypes_total']:>4} {s['child_tables']:>5} {len(s['submittable']):>4} {len(s['reports']):>4} "
          f"{c.get('.py',0):>7} {c.get('.py_test',0):>7} {c.get('.js',0)+c.get('.ts',0)+c.get('.vue',0):>6} {c.get('sql',0):>4} {c.get('whitelist',0):>4}")
print("--- shared folders")
for k, s in sorted(shared.items(), key=lambda x: -x[1]["code"].get(".py", 0)):
    c = s["code"]
    print(f"{k:22} py={c.get('.py',0)} py_test={c.get('.py_test',0)} js={c.get('.js',0)+c.get('.ts',0)+c.get('.vue',0)}")
