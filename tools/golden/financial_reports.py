"""Golden test Trial Balance dan bagian Balance Sheet / Profit and Loss terhadap fungsi ERPNext asli (pohon akun,
akumulasi ke induk, netto, saringan nol, baris total). Dibandingkan dengan `trial_balance::build` dan
`financial_statements::build_section`.

Pemakaian: python tools/golden/financial_reports.py <folder frappe/frappe> <folder erpnext/erpnext> <keluaran>
           [jumlah] [seed]
"""

import datetime
import functools
import json
import math
import os
import random
import re
import sys
from decimal import MAX_PREC, ROUND_HALF_UP, Decimal, localcontext

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from frappe_stub import Dict, load_functions  # noqa: E402

frappe_dir, erpnext_dir, out = sys.argv[1], sys.argv[2], sys.argv[3]
count = int(sys.argv[4]) if len(sys.argv) > 4 else 60
rng = random.Random(int(sys.argv[5]) if len(sys.argv) > 5 else 17)
report_dir = os.path.join(erpnext_dir, "accounts", "report")

base = {"math": math, "Decimal": Decimal, "MAX_PREC": MAX_PREC, "ROUND_HALF_UP": ROUND_HALF_UP,
        "localcontext": localcontext}
base["frappe"] = Dict(get_system_settings=lambda key: None, _dict=Dict)
load_functions(os.path.join(frappe_dir, "utils", "data.py"),
               ["flt", "cint", "rounded", "_bankers_rounding_legacy", "_round_away_from_zero", "_bankers_rounding"],
               base)
base.update(_=lambda s: s, cstr=lambda v: "" if v is None else str(v), get_zero_cutoff=lambda c: 0.005,
            functools=functools, re=re)

fs = dict(base)
load_functions(os.path.join(report_dir, "financial_statements.py"),
               ["filter_accounts", "sort_accounts", "filter_out_zero_value_rows", "get_period_keys_for_total",
                "is_dimension_grouped", "_matches_dimension_value", "calculate_values",
                "accumulate_values_into_parents", "prepare_data", "add_total_row"], fs)
tb = dict(base)
load_functions(os.path.join(report_dir, "trial_balance", "trial_balance.py"),
               ["value_fields", "calculate_values", "calculate_total_row", "accumulate_values_into_parents",
                "prepare_data", "prepare_opening_closing", "hide_group_accounts"], tb)

ROOTS = [("Asset", "Balance Sheet", "1"), ("Liability", "Balance Sheet", "2"), ("Equity", "Balance Sheet", "3"),
         ("Income", "Profit and Loss", "4"), ("Expense", "Profit and Loss", "5")]
WORDS = ["Kas", "Bank", "Piutang", "Sewa", "Gaji", "Modal", "Laba", "Aset", "Utang", "Jual", "Pajak", "Biaya"]


def chart(numbered, roots):
    """Akun dalam urutan `lft`."""
    accounts, serial = [], [0]

    def add(parent, root_type, report_type, prefix, level):
        serial[0] += 1
        label = f"{rng.choice(WORDS)} {serial[0]}"
        number = f"{prefix}{rng.randint(10, 99)}{serial[0]:02d}" if numbered else ""
        name = f"{number} - {label}" if numbered else label
        is_group = 1 if level == 0 or (level == 1 and rng.random() < 0.6) else 0
        accounts.append({"name": name, "account_name": label, "account_number": number, "parent_account": parent,
                         "root_type": root_type, "report_type": report_type, "is_group": is_group,
                         "include_in_gross": 0, "account_type": "", "lft": serial[0]})
        if is_group:
            for _ in range(rng.randint(1, 3)):
                add(name, root_type, report_type, prefix, level + 1)

    for root_type, report_type, prefix in roots:
        add(None, root_type, report_type, prefix, 0)
    return accounts


def amounts():
    """Nilai kecil yang sering saling meniadakan, agar saringan nol teruji."""
    return float(rng.choice([0, 0, 100, -100, 250, -250, 1234.5]))


def clean(value):
    return round(float(value or 0), 3) + 0.0


def trial_balance():
    numbered = rng.random() < 0.3
    accounts = chart(numbered, ROOTS)
    leaves = [a["name"] for a in accounts if not a["is_group"]]
    opening, period = {}, {}
    for name in leaves:
        if rng.random() < 0.6:
            opening[name] = [abs(amounts()), abs(amounts())]
        if rng.random() < 0.6:
            period[name] = [abs(amounts()), abs(amounts())]
    filters = {"company": "_C", "from_date": "2026-01-01", "to_date": "2026-12-31",
               "show_net_values": rng.choice([0, 1]), "show_zero_values": rng.choice([0, 0, 1]),
               "show_group_accounts": rng.choice([0, 1, 1])}
    wrapped = Dict(filters)
    tree, by_name, children = fs["filter_accounts"]([Dict(a) for a in accounts])
    tb["calculate_values"](
        tree,
        {n: [Dict(debit=d, credit=c, is_opening="No")] for n, (d, c) in period.items()},
        {n: {"opening_debit": d, "opening_credit": c} for n, (d, c) in opening.items()},
        filters["show_net_values"],
    )
    tb["accumulate_values_into_parents"](tree, by_name)
    data = tb["prepare_data"](tree, wrapped, children, "IDR")
    data = fs["filter_out_zero_value_rows"](data, children, show_zero_values=filters["show_zero_values"])
    expected = [[r.get("account") or "", r.get("account_name") or "", int(r.get("indent") or 0),
                 [clean(r.get(k)) for k in tb["value_fields"]]] for r in data]
    return {"kind": "tb", "filters": filters, "accounts": accounts, "opening": opening, "period": period,
            "expected": expected}


def month(year, m):
    first = datetime.date(year, m, 1)
    return first, datetime.date(year, m + 1, 1) - datetime.timedelta(days=1)


def section():
    numbered = rng.random() < 0.3
    root = rng.choice(ROOTS)
    accounts = chart(numbered, [root])
    leaves = [a["name"] for a in accounts if not a["is_group"]] or [accounts[0]["name"]]
    months = sorted(rng.sample(range(1, 7), rng.randint(1, 3)))
    start, end = month(2026, months[0])[0], month(2026, months[-1])[1]
    periods = []
    for m in range(months[0], months[-1] + 1):
        first, last = month(2026, m)
        periods.append(Dict(key=f"p{m}", from_date=first, to_date=last, year_start_date=start,
                            year_end_date=end, to_date_fiscal_year="2026"))
    entries = []
    for _ in range(rng.randint(0, 10)):
        posting = datetime.date(2025, 11, 1) + datetime.timedelta(days=rng.randint(0, 240))
        value = amounts()
        entries.append(Dict(account=rng.choice(leaves), posting_date=posting, debit=max(value, 0.0),
                            credit=max(-value, 0.0), fiscal_year=str(posting.year)))
    balance_must_be = rng.choice(["Debit", "Credit"])
    flags = {"accumulated_values": rng.choice([0, 1]), "ignore_accumulated_values_for_fy": rng.choice([0, 0, 1]),
             "show_zero_values": rng.choice([0, 0, 1])}
    tree, by_name, children = fs["filter_accounts"]([Dict(a) for a in accounts])
    fs["calculate_values"](by_name, {"all": entries}, periods, flags["accumulated_values"],
                           flags["ignore_accumulated_values_for_fy"])
    fs["accumulate_values_into_parents"](tree, by_name, periods)
    data = fs["prepare_data"](tree, balance_must_be, periods, "IDR", flags["accumulated_values"])
    data = fs["filter_out_zero_value_rows"](data, children, flags["show_zero_values"])
    if data:
        fs["add_total_row"](data, root[0], balance_must_be, periods, "IDR")
    keys = [p.key for p in periods] + ["total", "opening_balance"]
    expected = [[r.get("account") or "", r.get("account_name") or "", int(r.get("indent") or 0),
                 [clean(r.get(k)) for k in keys]] for r in data]
    iso = lambda d: d.isoformat()
    return {"kind": "section", "accounts": accounts, "root_type": root[0], "balance_must_be": balance_must_be,
            **flags,
            "periods": [{k: (iso(v) if isinstance(v, datetime.date) else v) for k, v in p.items()}
                        for p in periods],
            "entries": [{k: (iso(v) if isinstance(v, datetime.date) else v) for k, v in e.items()}
                        for e in entries],
            "expected": expected}


cases = [trial_balance() for _ in range(count)] + [section() for _ in range(count * 2)]
with open(out, "w", encoding="utf-8", newline="\n") as f:
    f.write("[\n" + ",\n".join(json.dumps(c, separators=(",", ":")) for c in cases) + "\n]\n")
print(len(cases), sum(len(c["expected"]) for c in cases))
