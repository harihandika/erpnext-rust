"""Golden test `process_gl_map` dan `process_debit_credit_difference` terhadap `general_ledger.py` ERPNext asli.

Pemakaian: python tools/golden/general_ledger.py <folder frappe/frappe> <folder erpnext/erpnext> <keluaran> [jumlah] [seed]
"""

import json
import math
import os
import random
import sys
from decimal import MAX_PREC, ROUND_HALF_UP, Decimal, localcontext

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from frappe_stub import Dict, load_functions  # noqa: E402

frappe_dir, erpnext_dir, out = sys.argv[1], sys.argv[2], sys.argv[3]
count = int(sys.argv[4]) if len(sys.argv) > 4 else 500
rng = random.Random(int(sys.argv[5]) if len(sys.argv) > 5 else 3)


class Entry(Dict):
    pass


class Error(Exception):
    pass


def throw(message, *a, **k):
    raise Error(message)


ns = {"math": math, "Decimal": Decimal, "MAX_PREC": MAX_PREC, "ROUND_HALF_UP": ROUND_HALF_UP,
      "localcontext": localcontext}
frappe = Dict(get_system_settings=lambda key: None, _dict=Entry, throw=throw,
              get_cached_value=lambda *a, **k: "IDR", get_meta=lambda name: Dict(get_field=lambda f: None,
                                                                                 has_field=lambda f: False))
ns["frappe"] = frappe
load_functions(os.path.join(frappe_dir, "utils", "data.py"),
               ["flt", "cint", "rounded", "_bankers_rounding_legacy", "_round_away_from_zero", "_bankers_rounding"], ns)
ns.update(_=lambda s: s, bold=str, get_link_to_form=lambda *a: a[-1],
          erpnext=Dict(get_default_company=lambda: "_C", get_company_currency=lambda c: "IDR"),
          get_accounting_dimensions=lambda: [], get_checks_for_pl_and_bs_accounts=lambda: [],
          get_field_precision=lambda *a, **k: 2, distribute_gl_based_on_cost_center_allocation=lambda gl_map, *a: gl_map,
          get_round_off_account_and_cost_center=lambda *a, **k: ("Bulat - C", "Utama - C", None))
load_functions(os.path.join(erpnext_dir, "accounts", "general_ledger.py"), [
    "process_gl_map", "merge_similar_entries", "get_merge_properties", "get_merge_key", "check_if_in_list",
    "toggle_debit_credit_if_negative", "process_debit_credit_difference", "get_debit_credit_difference",
    "get_debit_credit_allowance", "make_round_off_gle", "update_accounting_dimensions", "has_opening_entries",
    "get_transaction_currency_precision", "raise_debit_credit_not_equal_error"], ns)

FIELDS = ["debit", "credit", "debit_in_account_currency", "credit_in_account_currency",
          "debit_in_transaction_currency", "credit_in_transaction_currency"]
ACCOUNTS = ["Kas - C", "Piutang - C", "Jual - C", "Bulat - C"]


def amount():
    return rng.choice([0.0, 100.0, 0.005, 0.015, 33.335, rng.randrange(1, 100000) / 100,
                       rng.randrange(1, 10**6) / 1000, -rng.randrange(1, 10000) / 100])


def line():
    e = Entry(account=rng.choice(ACCOUNTS), cost_center=rng.choice(["Utama - C", "Lain - C", ""]), party="",
              party_type="", voucher_type=None, voucher_no="V", company="_C", posting_date="2026-01-01",
              remarks="r", is_opening="No", post_net_value=rng.random() < 0.1, _skip_merge=rng.random() < 0.1,
              transaction_currency="IDR")
    side = rng.choice(["d", "c", "both"])
    d = amount() if side in ("d", "both") else 0.0
    c = amount() if side in ("c", "both") else 0.0
    for name in ("", "_in_account_currency", "_in_transaction_currency"):
        e["debit" + name], e["credit" + name] = d, c
    return e


def dump(e):
    return {"account": e.account, "cost_center": e.cost_center or "",
            "values": [repr(float(e.get(f) or 0)) for f in FIELDS]}


cases = []
for _ in range(count):
    voucher_type = rng.choice(["Sales Invoice", "Journal Entry", "Payment Entry"])
    lines = [line() for _ in range(rng.randrange(1, 7))]
    # kebanyakan kasus dibuat hampir seimbang
    if rng.random() < 0.8:
        total = sum(ns["flt"](e.debit) - ns["flt"](e.credit) for e in lines)
        rest = round(-total + rng.choice([0, 0, 0.01, -0.02, 0.04, 0.3, -0.45, 0.6]), 3)
        last = line()
        for name in ("", "_in_account_currency", "_in_transaction_currency"):
            last["debit" + name], last["credit" + name] = max(rest, 0.0), max(-rest, 0.0)
        lines.append(last)
    for e in lines:
        e.voucher_type = voucher_type
    merge = rng.random() < 0.85
    case = {"voucher_type": voucher_type, "merge": merge,
            "input": [dict(dump(e), net=e.post_net_value, skip=e._skip_merge) for e in lines]}
    gl_map = ns["process_gl_map"](lines, merge)
    case["processed"] = [dump(e) for e in gl_map]
    if len(gl_map) > 1:
        try:
            ns["process_debit_credit_difference"](gl_map)
            case["balanced"] = [dump(e) for e in gl_map]
        except Error as error:
            case["error"] = str(error)
    cases.append(case)

with open(out, "w", encoding="utf-8") as f:
    f.write("[\n" + ",\n".join(json.dumps(c, separators=(",", ":")) for c in cases) + "\n]\n")
print(len(cases), sum("balanced" in c for c in cases), sum("error" in c for c in cases))
