"""Golden test `frappe_core::float` terhadap `rounded`, `remainder`, dan `sum` Python.

Pemakaian: python tools/golden/rounding.py <folder frappe/frappe> crates/frappe_core/tests/golden
"""

import math
import os
import random
import sys
from decimal import MAX_PREC, ROUND_HALF_UP, Decimal, localcontext

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from frappe_stub import Dict, load_functions  # noqa: E402

frappe_dir, out_dir = sys.argv[1], sys.argv[2]
ns = {"frappe": Dict(get_system_settings=lambda key: None), "math": math, "Decimal": Decimal, "MAX_PREC": MAX_PREC, "ROUND_HALF_UP": ROUND_HALF_UP, "localcontext": localcontext}
load_functions(
    os.path.join(frappe_dir, "utils", "data.py"),
    ["flt", "cint", "rounded", "_bankers_rounding_legacy", "_round_away_from_zero", "_bankers_rounding", "remainder"],
    ns,
)
METHODS = ["Banker's Rounding (legacy)", "Banker's Rounding", "Commercial Rounding"]
rng = random.Random(11)
values = [0.0, 0.5, 1.5, 2.5, -0.5, -1.5, 2.675, 1.005, 1.245, -1.235, 43.5, 42.5, 10500.5666, 1.234999999999]
values += [4e15 + 0.5, 123456789012.345, 1e-9, -1e-9, 999.995]
for _ in range(400):
    digits = rng.randrange(1, 7)
    v = rng.randrange(-(10**8), 10**8) / 10**digits
    values.append(v)
    values.append((rng.randrange(-(10**6), 10**6) * 10 + 5) / 10**digits)  # seri
    values.append(rng.uniform(-1e6, 1e6))

with open(os.path.join(out_dir, "rounding.tsv"), "w", encoding="utf-8") as f:
    for v in values:
        p = rng.choice([0, 1, 2, 2, 2, 3, 4, 6, 9])
        row = [repr(v), str(p)] + [repr(float(ns["rounded"](v, p, m))) for m in METHODS]
        den = rng.choice([0.05, 0.25, 0.5, 1.0, 100.0])
        row += [repr(den), repr(float(ns["remainder"](v, den, p)))] if p <= 6 else ["", ""]
        f.write("\t".join(row) + "\n")
with open(os.path.join(out_dir, "sum.tsv"), "w", encoding="utf-8") as f:
    for _ in range(100):
        xs = [rng.choice([rng.uniform(-1e3, 1e3), rng.randrange(10**6) / 100, 0.1]) for _ in range(rng.randrange(1, 12))]
        f.write("\t".join([repr(float(sum(xs)))] + [repr(x) for x in xs]) + "\n")
print(len(values))
