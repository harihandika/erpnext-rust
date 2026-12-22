"""Bagan akun standar ERPNext sebagai data, dan hasil `create_charts` Python asli untuk golden test (ACC-04-019).

Pemakaian: python tools/golden/chart_of_accounts.py <folder erpnext/erpnext> crates/erp_accounts_core

Menulis `charts/<nama>.json` (daftar node berurutan) dan `tests/golden/chart_of_accounts.json`.
"""

import importlib.util
import json
import os
import sys
import types

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from frappe_stub import Dict, load_functions  # noqa: E402

erpnext_dir, crate = sys.argv[1], sys.argv[2]
folder = os.path.join(erpnext_dir, "accounts", "doctype", "account", "chart_of_accounts")
sys.modules["frappe"] = types.SimpleNamespace(_=lambda text: text)


def chart_data(file):
    spec = importlib.util.spec_from_file_location(file, os.path.join(folder, "verified", file + ".py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module.get()


META = ["account_name", "account_number", "account_type", "account_category", "root_type", "is_group", "tax_rate",
        "account_currency"]


def nodes(children):
    out = []
    for name, child in children.items():
        if name in META:
            continue
        meta = {k: v for k, v in child.items() if k in META}
        out.append([name, meta, nodes(child)])
    return out


class Account(Dict):
    def __init__(self, values, created):
        super().__init__(values)
        self.__dict__["created"] = created
        self["flags"] = Dict()

    def insert(self):
        number = self.account_number
        self["name"] = " - ".join(([number] if number else []) + [self.account_name.strip(), "C"])
        self.__dict__["created"].append({k: v for k, v in self.items() if k not in ("flags", "doctype", "company")})


golden = {}
for label, file in [("Standard", "standard_chart_of_accounts"),
                    ("Standard with Numbers", "standard_chart_of_accounts_with_account_number")]:
    chart = chart_data(file)
    slug = label.lower().replace(" ", "_")
    with open(os.path.join(crate, "charts", slug + ".json"), "w", encoding="utf-8") as f:
        json.dump(nodes(chart), f, ensure_ascii=False, separators=(",", ":"))
        f.write("\n")
    created = []
    flags = Dict()
    frappe = Dict(get_doc=lambda values: Account(values, created), get_cached_value=lambda *a: "IDR",
                  local=Dict(flags=flags))
    ns = {"frappe": frappe, "get_chart": lambda *a: chart, "rebuild_company_accounts_tree": lambda c: None,
          "cstr": lambda v: "" if v is None else str(v), "unidecode": lambda s: s}
    load_functions(os.path.join(folder, "chart_of_accounts.py"),
                   ["create_charts", "add_suffix_if_duplicate", "identify_is_group", "get_chart_metadata_fields"], ns)
    ns["create_charts"]("_C", label)
    golden[label] = created
    print(label, len(created))

with open(os.path.join(crate, "tests", "golden", "chart_of_accounts.json"), "w", encoding="utf-8") as f:
    json.dump(golden, f, ensure_ascii=False, separators=(",", ":"))
    f.write("\n")
