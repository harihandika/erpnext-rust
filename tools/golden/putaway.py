"""Golden test `erp_stock_core::putaway::allocate` terhadap `_apply_putaway_rule` ERPNext asli.

Pemakaian: python -I tools/golden/putaway.py <folder erpnext/erpnext> <file keluaran> [jumlah] [seed]
"""

import copy
import json
import os
import random
import sys
from math import floor

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from frappe_stub import Dict, load_functions  # noqa: E402

erpnext_dir, out = sys.argv[1], sys.argv[2]
count = int(sys.argv[3]) if len(sys.argv) > 3 else 400
rng = random.Random(int(sys.argv[4]) if len(sys.argv) > 4 else 17)


def flt(value, precision=None):
    value = float(value or 0)
    return value if precision is None else round(value, precision)


state = {"rules": {}, "unassigned": [], "whole": set()}


class Frappe:
    _dict = Dict

    def parse_json(self, value):
        return value

    def get_cached_value(self, doctype, name, field):
        return 1 if name in state["whole"] else 0

    def msgprint(self, *args, **kwargs):
        pass


ns = {
    "frappe": Frappe(),
    "_": lambda s: s,
    "copy": copy,
    "floor": floor,
    "flt": flt,
    "cint": lambda v: int(float(v or 0)),
    "cstr": lambda v: "" if v is None else str(v),
    "get_serial_nos": lambda text: [s.strip() for s in text.split("\n") if s.strip()],
    "get_putaway_rules": lambda items, company: copy.deepcopy(state["rules"]),
    "_split_bundles": lambda *a, **k: None,
    "show_unassigned_items_message": lambda rows: state["unassigned"].extend(rows),
}
load_functions(
    os.path.join(erpnext_dir, "stock", "doctype", "putaway_rule", "putaway_rule.py"),
    ["_apply_putaway_rule", "_items_changed", "select_vacant_rules", "add_row", "get_serial_nos_to_allocate"],
    ns,
)

WAREHOUSES = ["W1", "W2", "W3", "W4", "S"]


def case(index):
    items = [f"I{i}" for i in range(rng.randint(1, 3))]
    rules = {}
    for item in items:
        rows = []
        for n in range(rng.choice([0, 1, 2, 3])):
            rows.append(
                Dict(
                    name=f"R-{item}-{n}",
                    warehouse=rng.choice(WAREHOUSES[:4] + ["S"]),
                    free_space=float(rng.choice([0, 3, 5, 10, 12, 25, 7.5])),
                    priority=rng.choice([1, 1, 2, 3]),
                )
            )
        if rows:
            # urutan `get_putaway_rules`: prioritas lalu kapasitas terbesar
            rows.sort(key=lambda r: (r.priority, -r.free_space))
            rules[item] = rows
    stock_entry = rng.random() < 0.4
    whole = rng.random() < 0.3
    lines = []
    for n in range(rng.randint(1, 3)):
        qty = rng.choice([0, 1, 4, 6, 10, 15, 30, 2.5])
        factor = rng.choice([1, 1, 2, 12, 0.5])
        serials = [f"SN{n}-{k}" for k in range(int(qty * factor))] if rng.random() < 0.3 else []
        if serials and rng.random() < 0.3:
            serials = serials[: len(serials) // 2]
        line = {
            "item_code": rng.choice(items),
            "qty": float(qty),
            "conversion_factor": float(factor),
            "whole": whole,
            "source": "S" if stock_entry and rng.random() < 0.7 else "",
            "warehouse": "" if stock_entry else rng.choice(WAREHOUSES[:2]),
            "target": rng.choice(["", "W2"]) if stock_entry else "",
            "serial_nos": serials,
        }
        lines.append(line)
    return rules, lines, stock_entry, whole


cases = []
for index in range(count):
    rules, lines, stock_entry, whole = case(index)
    state.update(rules=rules, unassigned=[], whole={"Box"} if whole else set())
    rows = []
    for i, line in enumerate(lines):
        rows.append(
            Dict(
                line=i,
                doctype="Stock Entry Detail" if stock_entry else "Purchase Receipt Item",
                item_code=line["item_code"],
                qty=line["qty"],
                conversion_factor=line["conversion_factor"],
                uom="Box",
                s_warehouse=line["source"] or None,
                warehouse=line["warehouse"] or None,
                t_warehouse=line["target"] or None,
                serial_no="\n".join(line["serial_nos"]) or None,
                rejected_qty=0,
                idx=i + 1,
            )
        )
    result = ns["_apply_putaway_rule"](
        "Stock Entry" if stock_entry else "Purchase Receipt", rows, "C", sync=True
    )
    # `sync` mengembalikan baris asal bila tidak ada yang berubah; di sini hasil pembagian dibandingkan hanya
    # bila berubah
    changed = result is not None and any(r.get("name", 1) is None for r in result)
    output = []
    if changed:
        for r in result:
            warehouse = r.t_warehouse if stock_entry else r.warehouse
            output.append(
                {
                    "line": r.line,
                    "qty": r.qty,
                    "warehouse": warehouse or "",
                    "rule": r.putaway_rule or "",
                    "serial_no": r.serial_no or "",
                }
            )
    cases.append(
        {
            "rules": {k: [dict(r) for r in v] for k, v in rules.items()},
            "lines": lines,
            "stock_entry": stock_entry,
            "changed": changed,
            "rows": output,
            "unassigned": [[a, b] for a, b in state["unassigned"]],
        }
    )

with open(out, "w", encoding="utf-8", newline="\n") as f:
    json.dump(cases, f, separators=(",", ":"))
    f.write("\n")
print(len(cases), "kasus,", sum(c["changed"] for c in cases), "berubah")
