"""Golden test `erp_stock::landed_cost::distribute` terhadap `set_applicable_charges_on_item` ERPNext asli.

Pemakaian: python -I tools/golden/landed_cost.py <folder erpnext/erpnext> <file keluaran> [jumlah] [seed]
"""

import json
import math
import os
import random
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from frappe_stub import Dict, load_functions  # noqa: E402

erpnext_dir, out = sys.argv[1], sys.argv[2]
count = int(sys.argv[3]) if len(sys.argv) > 3 else 400
rng = random.Random(int(sys.argv[4]) if len(sys.argv) > 4 else 19)


def flt(value, precision=None):
    """`flt` dengan "Banker's Rounding (legacy)", bawaan Frappe."""
    num = float(value or 0)
    if precision is None:
        return num
    multiplier = 10**precision
    num = round(num * multiplier if precision else num, 8)
    floor_num = math.floor(num)
    part = num - floor_num
    if not precision and part == 0.5:
        num = floor_num if floor_num % 2 == 0 else floor_num + 1
    elif part == 0.5:
        num = floor_num + 1
    else:
        num = round(num)
    return num / multiplier if precision else num


class Frappe:
    def whitelist(self, *args, **kwargs):
        return lambda function: function

    def scrub(self, value):
        return value.replace(" ", "_").replace("-", "_").lower()

    def bold(self, value):
        return value

    def throw(self, message, *args, **kwargs):
        raise ValueError(message)


ns = {"frappe": Frappe(), "_": lambda s: s, "flt": flt, "Document": object}
load_functions(
    os.path.join(erpnext_dir, "stock", "doctype", "landed_cost_voucher", "landed_cost_voucher.py"),
    ["LandedCostVoucher", "absorb_rounding_difference"],
    ns,
)

PRECISION = {"amount": 2, "qty": 3, "applicable_charges": 2}


class Item(Dict):
    def precision(self, field):
        return PRECISION[field]


class Voucher(ns["LandedCostVoucher"]):
    def get(self, key):
        return getattr(self, key)


def case():
    based_on = rng.choice(["Amount", "Qty"])
    negative = rng.random() < 0.15

    def value():
        number = rng.choice([1, 2, 3, 7, 10, 33.33, 100, 0.5, 1234.56, 0, 0.01])
        if rng.random() < 0.3:
            number = round(rng.uniform(0, 500), 2)
        # sesekali baris berlawanan tanda (retur sebagian)
        sign = -1 if negative != (rng.random() < 0.08) else 1
        return number * sign

    items = [Item(amount=value(), qty=value()) for _ in range(rng.randint(1, 7))]
    total = rng.choice([1, 10, 100, 99.99, 0.01, 0.05, 1000.01, -50, round(rng.uniform(0, 900), 2)])
    voucher = Voucher()
    voucher.items = items
    voucher.taxes = [Dict(base_amount=total)]
    voucher.distribute_charges_based_on = based_on
    voucher.total_taxes_and_charges = 0
    voucher.set_total_taxes_and_charges()
    try:
        voucher.set_applicable_charges_on_item()
        charges = [item.applicable_charges for item in items]
    except ValueError:
        charges = None
    return {
        "basis": [item[based_on.lower()] for item in items],
        "basis_precision": PRECISION[based_on.lower()],
        "total": total,
        "charges": charges,
    }


cases = [case() for _ in range(count)]
with open(out, "w", encoding="utf-8", newline="\n") as f:
    json.dump(cases, f, separators=(",", ":"))
    f.write("\n")
print(len(cases), "kasus,", sum(c["charges"] is None for c in cases), "total dasar nol")
