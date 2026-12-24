"""Golden test `erp_stock::reports::invariant` terhadap `add_invariant_check_fields` ERPNext asli.

Pemakaian: python -I tools/golden/invariant_check.py <folder erpnext/erpnext> <file keluaran> [jumlah] [seed]
"""

import json
import math
import os
import random
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from frappe_stub import Dict, load_functions  # noqa: E402

erpnext_dir, out = sys.argv[1], sys.argv[2]
count = int(sys.argv[3]) if len(sys.argv) > 3 else 250
rng = random.Random(int(sys.argv[4]) if len(sys.argv) > 4 else 7)

CURRENCY_PRECISION = 2
FLOAT_PRECISION = 3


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


case_state = {}


class Db:
    def get_value(self, doctype, name, field, **kwargs):
        return case_state["batchwise"].get(name, 0)

    def get_single_value(self, doctype, field):
        return FLOAT_PRECISION


class Frappe:
    db = Db()
    _dict = Dict

    def get_cached_value(self, *args, **kwargs):
        return "_C"

    def get_all(self, doctype, filters=None, fields=None, as_list=False, **kwargs):
        names = set(filters["name"][1])
        return [(k, v) for k, v in case_state["reco"].items() if k in names]


ns = {
    "frappe": Frappe(),
    "flt": flt,
    "cint": lambda v: int(v or 0),
    "json": json,
    "get_valuation_method": lambda item, company: case_state["method"],
    "get_stock_value_precision": lambda: CURRENCY_PRECISION,
}
load_functions(
    os.path.join(
        erpnext_dir, "stock", "report", "stock_ledger_invariant_check", "stock_ledger_invariant_check.py"
    ),
    [
        "add_invariant_check_fields",
        "is_reco_balance_entry",
        "get_stock_reco_item_qty",
        "maintains_fifo_queue",
        "add_fifo_fields",
        "is_sle_has_correct_data",
    ],
    ns,
)


def make_rows():
    """Ledger acak yang sebagian besar konsisten, dengan sesekali galat."""
    rows, queue, qty, value = [], [], 0.0, 0.0
    batchwise = {}
    reco = {}
    for i in range(rng.randint(1, 7)):
        kind = rng.choice(["Stock Entry", "Stock Entry", "Stock Entry", "Stock Reconciliation"])
        batch = rng.choice(["", "", "", "BATCH-1", "BATCH-2"])
        serial = rng.choice(["", "", "", "", "SN-1"])
        bundle = rng.choice(["", "", "", "", "SB-1"])
        if batch:
            batchwise.setdefault(batch, rng.randint(0, 1))
        receive = qty <= 0 or rng.random() < 0.6
        before_value = value
        if receive:
            change = float(rng.randint(1, 20))
            rate = rng.choice([10.0, 12.5, 7.25, 33.33])
            queue.append([change, rate])
        else:
            change = -float(rng.randint(1, max(int(qty), 1)))
            rest = -change
            while rest > 0 and queue:
                take = min(rest, queue[0][0])
                queue[0][0] -= take
                rest -= take
                if queue[0][0] <= 0:
                    queue.pop(0)
        qty += change
        value = round(sum(q * r for q, r in queue), 2)
        row = Dict(
            name=f"SLE-{i}",
            voucher_type=kind,
            voucher_no=f"V-{i}",
            voucher_detail_no=f"D-{i}",
            batch_no=batch,
            serial_no=serial,
            serial_and_batch_bundle=bundle,
            is_adjustment_entry=1 if rng.random() < 0.1 else 0,
            actual_qty=change,
            qty_after_transaction=qty,
            stock_value=value,
            stock_value_difference=round(value - before_value, 2),
            valuation_rate=round(value / qty, 6) if qty else 0.0,
            stock_queue=json.dumps(queue),
        )
        # galat buatan
        fault = rng.random()
        if fault < 0.08:
            row.qty_after_transaction = qty + 1
        elif fault < 0.16:
            row.stock_value = value + 5
        elif fault < 0.2:
            row.valuation_rate = row.valuation_rate + 1.5
        if kind == "Stock Reconciliation" and rng.random() < 0.7:
            reco[f"D-{i}"] = row.qty_after_transaction if rng.random() < 0.8 else qty + 2
        rows.append(row)
    return rows, batchwise, reco


FIELDS = [
    "use_batchwise_valuation",
    "consumption_rate",
    "balance_value_by_qty",
    "expected_qty_after_transaction",
    "stock_value_from_diff",
    "difference_in_qty",
    "valuation_diff",
    "diff_value_diff",
    "fifo_queue_qty",
    "fifo_stock_value",
    "fifo_valuation_rate",
    "fifo_qty_diff",
    "fifo_value_diff",
    "fifo_valuation_diff",
    "fifo_stock_diff",
    "fifo_difference_diff",
]

cases = []
incorrect = 0
for _ in range(count):
    rows, batchwise, reco = make_rows()
    method = rng.choice(["FIFO", "FIFO", "Moving Average", "LIFO"])
    opening = rng.choice([None, None, {"qty_after_transaction": 0.0, "stock_value": 0.0}])
    case_state.update(batchwise=batchwise, reco=reco, method=method)
    given = [dict(r) for r in rows]
    result = ns["add_invariant_check_fields"](
        rows, Dict(item_code="A", warehouse="W"), Dict(opening) if opening else None
    )
    correct = [bool(ns["is_sle_has_correct_data"](r, FLOAT_PRECISION, CURRENCY_PRECISION)) for r in result]
    incorrect += not all(correct)
    cases.append(
        {
            "rows": given,
            "method": method,
            "batchwise": batchwise,
            "reco": reco,
            "expected": [{f: r.get(f) for f in FIELDS} for r in result],
            "correct": correct,
        }
    )

with open(out, "w", encoding="utf-8", newline="\n") as f:
    json.dump(cases, f, separators=(",", ":"))
    f.write("\n")
print(f"{len(cases)} kasus, {incorrect} dengan baris salah")
