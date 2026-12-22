"""Golden test `fmt_money`, `money_in_words`, dan `num2words` untuk `frappe_core::format`.

Pemakaian (butuh `pip install num2words~=0.5.14`):
    python tools/golden/money.py <folder frappe/frappe> crates/frappe_core/tests/golden
"""

import json
import math
import os
import random
import re
import sys
import types
from dataclasses import dataclass
from decimal import Decimal
from typing import Any, Literal

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from frappe_stub import Dict, load_functions  # noqa: E402

from num2words import num2words  # noqa: E402

frappe_dir, out_dir = sys.argv[1], sys.argv[2]

CURRENCIES = {
    "IDR": {"symbol": "Rp", "symbol_on_right": 0, "fraction": "Sen", "fraction_units": 100},
    "USD": {"symbol": "$", "symbol_on_right": 0, "fraction": "Cent", "fraction_units": 100},
    "INR": {"symbol": "₹", "symbol_on_right": 0, "fraction": "Paisa", "fraction_units": 100},
    "KWD": {"symbol": "KD", "symbol_on_right": 1, "fraction": "Fils", "fraction_units": 1000},
    "JPY": {"symbol": "¥", "symbol_on_right": 0, "fraction": "Sen", "fraction_units": 100},
}
settings = Dict(number_format="#,###.##", rounding_method="Banker's Rounding (legacy)")


class DB:
    def get_value(self, doctype, name, field, cache=False):
        return CURRENCIES[name][field]


frappe = Dict(
    get_system_settings=lambda key: settings.get(key),
    db=DB(),
    defaults=Dict(get_global_default=lambda key: None),
    as_unicode=lambda s, encoding="utf-8": str(s),
    local=Dict(lang="en"),
    _=lambda msg, context=None: msg,
)

# `from frappe.utils import get_defaults` di dalam fungsi
utils = types.ModuleType("frappe.utils")
utils.get_defaults = lambda: {"currency": "INR"}
sys.modules["frappe"] = types.ModuleType("frappe")
sys.modules["frappe.utils"] = utils

ns = {"frappe": frappe, "math": math, "re": re, "Decimal": Decimal, "Any": Any, "Literal": Literal, "dataclass": dataclass}
load_functions(os.path.join(frappe_dir, "utils", "number_format.py"), ["NUMBER_FORMAT_MAP", "NumberFormat"], ns)
ns.update(
    get_number_format=lambda: ns["NumberFormat"].from_string(settings.number_format),
    get_currency_precision=lambda: None,
)
load_functions(
    os.path.join(frappe_dir, "utils", "data.py"),
    [
        "flt",
        "cint",
        "cstr",
        "rounded",
        "_bankers_rounding_legacy",
        "_round_away_from_zero",
        "_bankers_rounding",
        "fmt_money",
        "money_in_words",
        "in_words",
    ],
    ns,
)

rng = random.Random(7)
numbers = [0, 1, 7, 13, 20, 21, 99, 100, 101, 110, 115, 999, 1000, 1001, 1010, 1099, 1100, 1234, 9999, 10000, 10001]
numbers += [99999, 100000, 100001, 101000, 123456, 999999, 1000000, 1000001, 1234567, 9999999, 10000000, 10000001]
numbers += [100000000, 123456789, 1000000000, 9999999999, 10000000000, 2500000000123]
numbers += [rng.randrange(10 ** rng.randrange(1, 13)) for _ in range(150)]

with open(os.path.join(out_dir, "in_words.tsv"), "w", encoding="utf-8") as f:
    for n in numbers:
        f.write(f"{n}\t{ns['in_words'](n, True)}\t{ns['in_words'](n, False)}\n")

amounts = [0, 0.5, 1, 1.005, 2.675, 10, 999.994, 999.995, 1000, 1234.5, 100000, 1234567.891, -1, -0.001, -1234567.5, 0.00004]
amounts += [rng.randrange(10**10) / 1000 * rng.choice([1, -1]) for _ in range(40)]
cases = []
for fmt in ns["NUMBER_FORMAT_MAP"]:
    for amount in amounts:
        currency = rng.choice([None, "IDR", "KWD", "USD"])
        precision = rng.choice([None, 0, 2, 3, 6])
        cases.append(
            [amount, precision, currency, fmt, ns["fmt_money"](amount, precision=precision, currency=currency, format=fmt)]
        )
words = []
for fmt in ("#,###.##", "#,##,###.##"):
    settings.number_format = fmt
    for amount in [0, 0.05, 0.5, 1, 1.5, 21.21, 1000, 1234567.89, 100000.999, 3.001] + [
        rng.randrange(10**9) / 100 for _ in range(15)
    ]:
        for currency in ("IDR", "KWD", "INR"):
            words.append([amount, currency, fmt, ns["money_in_words"](amount, currency)])
with open(os.path.join(out_dir, "money.json"), "w", encoding="utf-8") as f:
    json.dump({"currencies": CURRENCIES, "fmt_money": cases, "money_in_words": words}, f, ensure_ascii=False)
    f.write("\n")
print(f"{len(numbers)} angka, {len(cases)} fmt_money, {len(words)} money_in_words")
