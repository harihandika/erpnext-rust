"""Golden test `erp_stock_core::balance` terhadap `update_entries_after.process_sle` ERPNext asli.

Pemakaian: python tools/golden/stock_balance.py <folder frappe/frappe> <folder erpnext/erpnext> <keluaran> [jumlah] [seed]
"""

import ast
import json
import math
import os
import random
import sys
from abc import ABC, abstractmethod, abstractproperty
from collections.abc import Callable
from decimal import MAX_PREC, ROUND_HALF_UP, Decimal, localcontext

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from frappe_stub import Dict, load_functions  # noqa: E402

frappe_dir, erpnext_dir, out = sys.argv[1], sys.argv[2], sys.argv[3]
count = int(sys.argv[4]) if len(sys.argv) > 4 else 500
rng = random.Random(int(sys.argv[5]) if len(sys.argv) > 5 else 5)


class Sle(Dict):
    """`frappe._dict`: `update` mengembalikan dirinya."""

    def update(self, other):
        super().update(other)
        return self

    def copy(self):
        return Sle(self)


ns = {"frappe": Dict(get_system_settings=lambda key: None, msgprint=lambda *a, **k: None, _dict=Sle), "math": math,
      "Decimal": Decimal, "MAX_PREC": MAX_PREC, "ROUND_HALF_UP": ROUND_HALF_UP, "localcontext": localcontext}
load_functions(os.path.join(frappe_dir, "utils", "data.py"),
               ["flt", "cint", "rounded", "_bankers_rounding_legacy", "_round_away_from_zero", "_bankers_rounding"], ns)
ns.update(ABC=ABC, abstractmethod=abstractmethod, abstractproperty=abstractproperty, Callable=Callable, QTY=0, RATE=1,
          StockBin=list, json=json, now=lambda: "", erpnext=Dict(is_perpetual_inventory_enabled=lambda company: 0),
          get_previous_sle_of_current_voucher=lambda sle: None, is_internal_transfer=lambda sle: False)
load_functions(os.path.join(erpnext_dir, "stock", "valuation.py"),
               ["BinWiseValuation", "FIFOValuation", "LIFOValuation", "round_rate", "round_off_if_near_zero"], ns)
load_functions(os.path.join(erpnext_dir, "stock", "stock_ledger.py"), ["update_entries_after"], ns)
Ledger = ns["update_entries_after"]


def walker(method, precision, currency_precision, allow_negative, fallback):
    w = object.__new__(Ledger)
    nothing = lambda *a, **k: None
    no = lambda *a, **k: False
    w.__dict__.update(
        args=Dict(), valuation_method=method, flt_precision=precision, currency_precision=currency_precision,
        prev_sle_dict={}, exceptions={}, allow_negative_stock=allow_negative, via_landed_cost_voucher=False,
        skip_serial_batch_valuation=False, company="_C", set_item_settings=nothing, validate_previous_sle_qty=nothing,
        get_dynamic_incoming_outgoing_rate=nothing, is_inward_transfer_leg=no, is_produced_row=no,
        has_inventory_dimensions=no, has_bundle_valuation=no, update_sle_valuation_fields=nothing,
        update_outgoing_rate_on_transaction=nothing, is_outward_internal_transfer_leg=no,
        is_specific_serial_batch_count=no, get_fallback_rate=lambda sle: fallback,
        check_if_allow_zero_valuation_rate=lambda *a: 0, get_reserved_stock_to_keep=lambda sle: 0,
        is_return_purchase_entry=lambda sle: sle.get("is_return"),
    )
    return w


def qty():
    return rng.choice([float(rng.randrange(1, 20)), rng.randrange(1, 100000) / 1000, 0.1, 0.2, 2.5])


def price():
    return rng.choice([0.0, 10.0, 12.5, 100.0, rng.randrange(1, 10**7) / 10**4, rng.uniform(0.001, 500)])


cases = []
for _ in range(count):
    method = rng.choice(["FIFO", "LIFO", "Moving Average"])
    precision, currency_precision = rng.choice([2, 3, 6]), rng.choice([0, 2, 3])
    allow_negative = rng.random() < 0.6
    fallback = price()
    w = walker(method, precision, currency_precision, allow_negative, fallback)
    rates = [price() for _ in range(3)]
    steps, on_hand = [], 0.0
    for i in range(rng.randrange(1, 14)):
        sle = Sle(item_code="I", warehouse="W", company="_C", actual_qty=0.0, incoming_rate=0.0, outgoing_rate=0.0,
                  voucher_type="Delivery Note", voucher_no=f"V{i}", voucher_detail_no=rng.choice(["d", None]),
                  serial_no=None, batch_no=None, stock_value_difference=0.0, posting_date="2026-01-01")
        kind = rng.random()
        if kind < 0.1:
            sle.voucher_type = "Stock Reconciliation"
            sle.qty_after_transaction, sle.valuation_rate = rng.choice([0.0, qty()]), rng.choice(rates)
        elif kind < 0.55:
            sle.actual_qty, sle.incoming_rate = qty(), rng.choice(rates)
        else:
            out_qty = rng.choice([qty(), abs(on_hand) or 1.0, abs(on_hand) / 3 or 2.0])
            sle.actual_qty = -out_qty
            sle.outgoing_rate = rng.choice([0.0, 0.0, rng.choice(rates)])
            sle.is_return = rng.random() < 0.15
        step = {"in": [repr(float(sle.actual_qty)), repr(float(sle.incoming_rate)), repr(float(sle.outgoing_rate))],
                "detail": sle.voucher_detail_no is not None, "return": bool(sle.get("is_return"))}
        if sle.voucher_type == "Stock Reconciliation":
            step["reco"] = [repr(float(sle.qty_after_transaction)), repr(float(sle.valuation_rate))]
        before = len(w.exceptions.get("W", []))
        w.process_sle(sle)
        if len(w.exceptions.get("W", [])) > before:
            step["short"] = repr(float(w.exceptions["W"][-1]["diff"]))
            steps.append(step)
            break
        on_hand = sle.qty_after_transaction
        step["out"] = [repr(float(x)) for x in (sle.qty_after_transaction, sle.valuation_rate, sle.stock_value,
                                                 sle.stock_value_difference, sle.incoming_rate)]
        step["queue"] = [[repr(float(q)), repr(float(r))] for q, r in json.loads(sle.stock_queue)]
        steps.append(step)
    cases.append({"method": method, "precision": precision, "currency_precision": currency_precision,
                  "allow_negative": allow_negative, "fallback": repr(float(fallback)), "steps": steps})

with open(out, "w", encoding="utf-8") as f:
    f.write("[\n" + ",\n".join(json.dumps(c, separators=(",", ":")) for c in cases) + "\n]\n")
print(len(cases), sum(len(c["steps"]) for c in cases))
