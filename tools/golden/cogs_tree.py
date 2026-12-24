"""Golden test `erp_stock::reports::accounting::cogs_rows` terhadap laporan COGS By Item Group ERPNext.

Pemakaian: python -I tools/golden/cogs_tree.py <folder erpnext/erpnext> <file keluaran> [jumlah] [seed]
"""

import json
import os
import random
import sys
from collections import OrderedDict

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from frappe_stub import Dict, load_functions  # noqa: E402

erpnext_dir, out = sys.argv[1], sys.argv[2]
count = int(sys.argv[3]) if len(sys.argv) > 3 else 200
rng = random.Random(int(sys.argv[4]) if len(sys.argv) > 4 else 11)

case_groups = []


class Frappe:
    _dict = Dict

    def get_all(self, doctype, fields=None, **kwargs):
        return [Dict(g) for g in case_groups]

    def bold(self, text):
        return f"<strong>{text}</strong>"


ns = {"frappe": Frappe(), "OrderedDict": OrderedDict}
load_functions(
    os.path.join(erpnext_dir, "stock", "report", "cogs_by_item_group", "cogs_by_item_group.py"),
    [
        "get_leveled_dict",
        "get_item_groups_dict",
        "update_leveled_dict",
        "assign_self_values",
        "assign_agg_values",
        "get_row",
    ],
    ns,
)


def make_tree():
    """Pohon acak sebagai nested set: daftar (name, is_group, lft, rgt)."""
    groups = []
    counter = [1]

    def node(depth):
        index = len(groups)
        groups.append(None)
        lft = counter[0]
        counter[0] += 1
        children = rng.randint(0, 3) if depth < 3 and len(groups) < 10 else 0
        if depth == 0:
            children = max(children, 1)
        for _ in range(children):
            node(depth + 1)
        rgt = counter[0]
        counter[0] += 1
        groups[index] = {"name": f"G{index}", "is_group": int(children > 0), "lft": lft, "rgt": rgt}

    node(0)
    return groups


cases = []
for _ in range(count):
    case_groups = make_tree()
    values = {g["name"]: float(rng.randint(-20, 60)) for g in case_groups if rng.random() < 0.6}
    leveled = ns["get_leveled_dict"]()
    ns["assign_self_values"](
        leveled, [Dict(item_group=k, stock_value_difference=-v) for k, v in values.items()]
    )
    ns["assign_agg_values"](leveled)
    rows = []
    for item in leveled.items():
        i = item[1]
        if i["agg_value"] == 0:
            continue
        rows.append(ns["get_row"](i["name"], i["agg_value"], i["is_group"], i["level"]))
        if i["self_value"] < i["agg_value"] and i["self_value"] > 0:
            rows.append(ns["get_row"](i["name"], i["self_value"], 0, i["level"] + 1))
    cases.append({"groups": case_groups, "values": values, "expected": rows})

with open(out, "w", encoding="utf-8", newline="\n") as f:
    json.dump(cases, f, separators=(",", ":"))
    f.write("\n")
print(f"{len(cases)} kasus")
