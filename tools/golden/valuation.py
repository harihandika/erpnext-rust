"""Golden test `erp_stock_core::valuation` terhadap `FIFOValuation` dan `LIFOValuation` ERPNext asli.

Pemakaian: python tools/golden/valuation.py <folder frappe/frappe> <folder erpnext/erpnext> <file keluaran> [jumlah] [seed]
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
rng = random.Random(int(sys.argv[5]) if len(sys.argv) > 5 else 7)

ns = {"frappe": Dict(get_system_settings=lambda key: None), "math": math, "Decimal": Decimal, "MAX_PREC": MAX_PREC,
      "ROUND_HALF_UP": ROUND_HALF_UP, "localcontext": localcontext}
load_functions(os.path.join(frappe_dir, "utils", "data.py"),
               ["flt", "cint", "rounded", "_bankers_rounding_legacy", "_round_away_from_zero", "_bankers_rounding"], ns)
ns.update(ABC=ABC, abstractmethod=abstractmethod, abstractproperty=abstractproperty, Callable=Callable, QTY=0, RATE=1,
          StockBin=list)
load_functions(os.path.join(erpnext_dir, "stock", "valuation.py"),
               ["BinWiseValuation", "FIFOValuation", "LIFOValuation", "round_rate", "round_off_if_near_zero"], ns)


def number():
    return rng.choice([
        float(rng.randrange(1, 20)), rng.randrange(1, 100000) / 1000, rng.choice([0.1, 0.2, 0.3, 10.0, 12.5]),
        rng.uniform(0.000001, 50),
    ])


def bins(rows):
    return [[repr(float(q)), repr(float(r))] for q, r in rows]


cases = []
for _ in range(count):
    method = rng.choice(["FIFO", "LIFO"])
    queue = ns[method + "Valuation"](None)
    rates = [number() for _ in range(3)] + [0.0]
    ops = []
    for _ in range(rng.randrange(1, 14)):
        total = sum(q for q, _ in queue.state)
        if rng.random() < 0.5:
            qty, rate = number(), rng.choice(rates)
            queue.add_stock(qty, rate)
            op = {"add": [repr(qty), repr(rate)]}
        else:
            # kadang persis menghabiskan stok, kadang melebihi (stok negatif)
            qty = rng.choice([number(), abs(total) or 1.0, abs(total) / 3 or 2.0, abs(total) + number()])
            rate, ret, generated = rng.choice(rates), rng.random() < 0.3, rng.choice(rates)
            consumed = queue.remove_stock(qty, rate, lambda: generated, ret)
            op = {"remove": [repr(float(qty)), repr(rate), repr(generated)], "return": ret, "consumed": bins(consumed)}
        op["state"] = bins(queue.state)
        op["total"] = [repr(float(x)) for x in queue.get_total_stock_and_value()]
        ops.append(op)
    cases.append({"method": method, "ops": ops})

with open(out, "w", encoding="utf-8") as f:
    f.write("[\n" + ",\n".join(json.dumps(c, separators=(",", ":")) for c in cases) + "\n]\n")
print(len(cases), sum(len(c["ops"]) for c in cases))
