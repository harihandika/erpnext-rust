"""Copy the DocType JSON definitions of one ERPNext module into a crate's `doctypes/` folder.

Usage (from the erpnext-rust folder):
    python -I tools/sync_doctypes.py ..\\erpnext quality_management crates\\erp_quality

The crate's build.rs generates Rust structs from these files. Re-run after updating ERPNext.
"""
import json
import os
import shutil
import sys

repo, module_folder, crate_dir = sys.argv[1:4]
src = os.path.join(repo, "erpnext", module_folder, "doctype")
dst = os.path.join(crate_dir, "doctypes")
os.makedirs(dst, exist_ok=True)

wanted = set()
for name in sorted(os.listdir(src)):
    jf = os.path.join(src, name, name + ".json")
    if not os.path.exists(jf):
        continue
    with open(jf, encoding="utf-8") as f:
        if json.load(f).get("doctype") != "DocType":
            continue
    shutil.copyfile(jf, os.path.join(dst, name + ".json"))
    wanted.add(name + ".json")

removed = [f for f in os.listdir(dst) if f.endswith(".json") and f not in wanted]
for f in removed:
    os.remove(os.path.join(dst, f))
print(f"{len(wanted)} DocType disalin ke {dst}" + (f", {len(removed)} dihapus" if removed else ""))
