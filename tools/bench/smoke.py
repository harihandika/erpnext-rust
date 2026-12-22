"""Uji asap erpnext-server di bench ERPNext sungguhan (workflow `bench.yml`).

Rust di :8001 (meneruskan rute yang belum diport ke Python), Python (gunicorn) di :8000, keduanya memakai database
site yang sama. Setiap pemeriksaan dicetak; keluar dengan kode 1 bila ada yang gagal. Hanya pustaka standar.

    python smoke.py <keys.json>
"""

import json
import sys
import urllib.error
import urllib.parse
import urllib.request
from datetime import datetime, timedelta, timezone

RUST = "http://test_site:8001"
PYTHON = "http://test_site:8000"
GOAL = "/api/resource/Quality Goal"
PROC = "/api/resource/Quality Procedure"
QP = "/api/method/erpnext.quality_management.doctype.quality_procedure.quality_procedure"
JAKARTA = timezone(timedelta(hours=7))

with open(sys.argv[1]) as f:
    _keys = json.load(f)
TOKEN = f"token {_keys['api_key']}:{_keys['api_secret']}"
failures = []


def check(name, ok, detail=""):
    print(("ok    " if ok else "GAGAL ") + name + ("" if ok else f"\n      {detail}"))
    if not ok:
        failures.append(name)
    return ok


def call(base, method, path, body=None, form=None, query=None, auth=True):
    url = base + urllib.parse.quote(path, safe="/")
    if query:
        url += "?" + urllib.parse.urlencode(query)
    headers = {"Accept": "application/json"}
    if auth:
        headers["Authorization"] = TOKEN
    data = None
    if body is not None:
        data = json.dumps(body).encode()
        headers["Content-Type"] = "application/json"
    if form is not None:
        data = urllib.parse.urlencode(form).encode()
        headers["Content-Type"] = "application/x-www-form-urlencoded"
    request = urllib.request.Request(url, data=data, method=method, headers=headers)
    try:
        with urllib.request.urlopen(request, timeout=60) as r:
            status, raw, hdrs = r.status, r.read(), r.headers
    except urllib.error.HTTPError as e:
        status, raw, hdrs = e.code, e.read(), e.headers
    try:
        payload = json.loads(raw) if raw else None
    except ValueError:
        payload = raw.decode(errors="replace")[:300]
    return status, payload, hdrs


def by_python(hdrs):
    return "gunicorn" in (hdrs.get("Server") or "").lower()


def exc_type(payload):
    return payload.get("exc_type") if isinstance(payload, dict) else None


# Beda yang diketahui (docs/HANDOVER.md): struct DocType Rust membaca teks kosong sebagai null, jadi kolom berisi ""
# tidak dikirim Rust, sedangkan Python mengirim "".
known = []


def diff(rust, python, path=""):
    out = []
    if isinstance(rust, dict) and isinstance(python, dict):
        for k in sorted(set(rust) | set(python)):
            if k not in rust and python[k] == "":
                known.append(f"{path}{k}: Python \"\", Rust tidak mengirim")
            elif k not in rust:
                out.append(f"{path}{k}: hanya Python = {python[k]!r}")
            elif k not in python:
                out.append(f"{path}{k}: hanya Rust = {rust[k]!r}")
            else:
                out += diff(rust[k], python[k], f"{path}{k}.")
    elif isinstance(rust, list) and isinstance(python, list) and len(rust) == len(python):
        for i, (r, p) in enumerate(zip(rust, python)):
            out += diff(r, p, f"{path}{i}.")
    elif rust != python:
        out.append(f"{path.rstrip('.')}: Rust {rust!r} != Python {python!r}")
    return out


def same_on_both(name, method, path, **kw):
    """Permintaan yang sama ke Rust dan Python: status dan `exc_type` harus sama."""
    rs, rp, _ = call(RUST, method, path, **kw)
    ps, pp, _ = call(PYTHON, method, path, **kw)
    check(name, (rs, exc_type(rp)) == (ps, exc_type(pp)),
          f"Rust {rs} {exc_type(rp)} {str(rp)[:200]} | Python {ps} {exc_type(pp)} {str(pp)[:200]}")


def same_doc(name, path):
    rs, rp, rh = call(RUST, "GET", path)
    ps, pp, _ = call(PYTHON, "GET", path)
    if not check(name + " (status)", rs == ps == 200 and not by_python(rh), f"Rust {rs} {rp} | Python {ps} {pp}"):
        return
    differences = diff(rp["data"], pp["data"])
    check(name + " sama dengan Python", not differences, "\n      ".join(differences))


def created(payload):
    return datetime.fromisoformat(payload["data"]["creation"])


# Penerusan ke Python.
s, p, h = call(RUST, "GET", "/api/method/ping", auth=False)
check("ping diteruskan ke Python", s == 200 and p == {"message": "pong"} and by_python(h), f"{s} {p}")
s, p, h = call(RUST, "GET", "/api/method/frappe.auth.get_logged_user")
check("token API sampai ke Python", s == 200 and p == {"message": "Administrator"} and by_python(h), f"{s} {p}")
s, p, h = call(RUST, "POST", "/api/resource/ToDo", body={"description": "lewat Rust"})
check("POST DocType yang belum diport diteruskan dengan body", s == 200 and by_python(h)
      and p["data"]["description"] == "lewat Rust", f"{s} {p}")
same_on_both("fungsi yang tidak ada", "GET", "/api/method/erpnext.tidak.ada")
same_on_both("halaman desk", "GET", "/app/quality-goal", auth=False)

# DocType yang diport dilayani Rust di database bersama.
s, p, h = call(RUST, "GET", GOAL)
check("list Quality Goal oleh Rust", s == 200 and not by_python(h) and isinstance(p.get("data"), list), f"{s} {p}")
same_on_both("list tanpa login", "GET", GOAL, auth=False)
same_on_both("dokumen yang tidak ada", "GET", GOAL + "/Tidak Ada")
same_on_both("field wajib kosong", "POST", GOAL, body={"frequency": "None"})

goal = {"goal": "Bench Rust", "frequency": "None", "objectives": [{"objective": "Uji Rust", "target": "10"}]}
s, rust_goal, h = call(RUST, "POST", GOAL, body=goal)
if check("insert Quality Goal oleh Rust", s == 200 and not by_python(h), f"{s} {rust_goal}"):
    s, python_goal, _ = call(PYTHON, "POST", GOAL, body={"goal": "Bench Python", "frequency": "None"})
    check("insert Quality Goal oleh Python", s == 200, f"{s} {python_goal}")
    now = datetime.now(JAKARTA).replace(tzinfo=None)
    gap = abs((created(rust_goal) - now).total_seconds())
    check("creation Rust memakai zona waktu System Settings (Asia/Jakarta)", gap < 120,
          f"creation {rust_goal['data']['creation']}, sekarang di Jakarta {now}")
    gap = abs((created(rust_goal) - created(python_goal)).total_seconds())
    check("creation Rust dan Python sejalan", gap < 120,
          f"Rust {rust_goal['data']['creation']}, Python {python_goal['data']['creation']}")
    s, p, _ = call(PYTHON, "GET", GOAL + "/Bench Rust")
    row = (p or {}).get("data", {}).get("objectives", [{}])[0]
    check("Python membaca dokumen tulisan Rust", s == 200 and row.get("objective") == "Uji Rust"
          and row.get("parent") == "Bench Rust" and row.get("parentfield") == "objectives"
          and row.get("parenttype") == "Quality Goal" and row.get("idx") == 1, f"{s} {p}")
    same_doc("dokumen tulisan Rust dibaca Rust", GOAL + "/Bench Rust")
    same_doc("dokumen tulisan Python dibaca Rust", GOAL + "/Bench Python")
    s, p, _ = call(PYTHON, "PUT", GOAL + "/Bench Rust", body={"frequency": "Daily", "date": "1"})
    check("Python menyimpan ulang dokumen tulisan Rust", s == 200, f"{s} {p}")
    s, p, _ = call(RUST, "GET", GOAL + "/Bench Rust")
    check("Rust membaca perubahan Python", s == 200 and p["data"]["frequency"] == "Daily", f"{s} {p}")
    s, p, _ = call(RUST, "PUT", GOAL + "/Bench Python", body={"frequency": "Weekly", "weekday": "Monday"})
    check("update oleh Rust", s == 200 and p["data"]["weekday"] == "Monday", f"{s} {p}")
    same_doc("dokumen ubahan Rust dibaca Rust", GOAL + "/Bench Python")
    s, p, h = call(RUST, "GET", "/api/method/frappe.client.get_count", query={"doctype": "Quality Goal"})
    check("get_count Python melihat tulisan Rust", s == 200 and p["message"] == 2 and by_python(h), f"{s} {p}")
    s, p, h = call(RUST, "DELETE", GOAL + "/Bench Python")
    check("delete oleh Rust", s == 202 and not by_python(h), f"{s} {p}")
    s, p, _ = call(PYTHON, "GET", GOAL + "/Bench Python")
    check("Python tidak menemukan dokumen yang dihapus Rust", s == 404, f"{s} {p}")

# Pohon Quality Procedure: induk dibuat Python, anak dibuat Rust lewat /api/method.
s, p, _ = call(PYTHON, "POST", PROC, body={"quality_procedure_name": "Induk Bench", "is_group": 1})
check("induk Quality Procedure oleh Python", s == 200, f"{s} {p}")
form = {"doctype": "Quality Procedure", "quality_procedure_name": "Anak Bench", "parent": "Induk Bench",
        "is_root": "false", "is_group": "0"}
s, p, h = call(RUST, "POST", QP + ".add_node", form=form)
check("add_node oleh Rust", s == 200 and not by_python(h) and p["message"]["name"] == "Anak Bench"
      and p["message"]["parent_quality_procedure"] == "Induk Bench", f"{s} {p}")
children = {"doctype": "Quality Procedure", "parent": "Induk Bench"}
rs, rp, rh = call(RUST, "GET", QP + ".get_children", query=children)
ps, pp, _ = call(PYTHON, "GET", QP + ".get_children", query=children)
check("get_children Rust sama dengan Python", rs == ps == 200 and rp == pp and not by_python(rh),
      f"Rust {rs} {rp} | Python {ps} {pp}")
_, parent, _ = call(PYTHON, "GET", PROC + "/Induk Bench")
_, child, _ = call(PYTHON, "GET", PROC + "/Anak Bench")
try:
    parent, child = parent["data"], child["data"]
    nested = parent["lft"] < child["lft"] < child["rgt"] < parent["rgt"]
except (KeyError, TypeError):
    nested = False
check("nested set Rust konsisten menurut Python", nested, f"induk {parent} anak {child}")
same_doc("induk tulisan Python dibaca Rust", PROC + "/Induk Bench")
same_doc("anak tulisan Rust dibaca Rust", PROC + "/Anak Bench")

for note in sorted(set(known)):
    print("catatan " + note)
print(f"\n{len(failures)} gagal" if failures else "\nSemua lulus")
sys.exit(1 if failures else 0)
