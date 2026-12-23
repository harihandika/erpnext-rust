"""Golden test General Ledger terhadap `get_data_with_opening_closing` ERPNext asli (saldo pembuka, total, penutup,
kelompok, voucher digabung, saldo berjalan). Dibandingkan dengan `erp_accounts::reports::general_ledger::build`.

Pemakaian: python tools/golden/gl_report.py <folder erpnext/erpnext> <keluaran> [jumlah] [seed]
"""

import datetime
import json
import os
import random
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from frappe_stub import Dict, load_functions  # noqa: E402

erpnext_dir, out = sys.argv[1], sys.argv[2]
count = int(sys.argv[3]) if len(sys.argv) > 3 else 120
rng = random.Random(int(sys.argv[4]) if len(sys.argv) > 4 else 13)

ACCOUNT_TYPES = {"Kas": "Cash", "Piutang": "Receivable", "Hutang": "Payable", "Jual": "Income Account",
                 "Beban": "Expense Account"}
PL_ACCOUNTS = ["Jual", "Beban"]
YEAR_START = datetime.date(2026, 1, 1)


def getdate(value):
    return value if isinstance(value, datetime.date) else datetime.date.fromisoformat(value)


def get_all(doctype, *args, **kwargs):
    if kwargs.get("pluck"):
        return list(PL_ACCOUNTS)
    if kwargs.get("as_list"):
        return list(ACCOUNT_TYPES.items())
    return []


immutable = {"value": 0}
frappe = Dict(get_single_value=lambda *a: immutable["value"], get_all=get_all, _dict=Dict)
ns = {"frappe": frappe, "_dict": Dict, "_": lambda s: s, "getdate": getdate,
      "cstr": lambda v: "" if v is None else str(v),
      "get_fiscal_year": lambda *a, **k: ("2026", YEAR_START, datetime.date(2026, 12, 31)),
      "get_supplier_invoice_details": dict}
load_functions(os.path.join(erpnext_dir, "accounts", "report", "general_ledger", "general_ledger.py"),
               ["DEBIT_CREDIT_DICT", "set_bill_no", "get_translated_labels_for_totals",
                "get_data_with_opening_closing", "get_totals_dict", "get_group_by_fields", "get_group_by_value",
                "initialize_gle_map", "get_accountwise_gle", "get_account_type_map", "get_result_as_list",
                "get_balance"], ns)

CATEGORIES = ["", "Categorize by Account", "Categorize by Party", "Categorize by Voucher",
              "Categorize by Voucher (Consolidated)"]


def entries():
    rows = []
    for i in range(rng.randint(1, 8)):
        voucher = f"JV-{i}"
        posting = datetime.date(2025, 11, 1) + datetime.timedelta(days=rng.randint(0, 420))
        is_opening = "Yes" if rng.random() < 0.1 else "No"
        party = rng.choice(["Ani", "Budi"])
        for line in range(rng.randint(1, 4)):
            account = rng.choice(list(ACCOUNT_TYPES))
            amount = rng.randint(1, 500) * 100
            debit = rng.random() < 0.5
            rate = rng.choice([1, 2])
            rows.append({
                "posting_date": posting, "account": account,
                "party_type": "Customer" if account in ("Piutang", "Hutang") else "",
                "party": party if account in ("Piutang", "Hutang") else "",
                "voucher_type": "Journal Entry", "voucher_no": voucher, "voucher_subtype": "", "remarks": "",
                "cost_center": rng.choice(["", "Pusat"]), "project": "", "is_opening": is_opening,
                "against_voucher": rng.choice(["", "", "INV-1", "INV-2"]),
                "debit": float(amount if debit else 0), "credit": float(0 if debit else amount),
                "debit_in_account_currency": float(amount * rate if debit else 0),
                "credit_in_account_currency": float(0 if debit else amount * rate),
                "debit_in_transaction_currency": float(amount if debit else 0),
                "credit_in_transaction_currency": float(0 if debit else amount),
                "creation": f"{i:03d}-{line}",
            })
    rows.sort(key=lambda r: (r["posting_date"], r["account"], r["creation"]))
    return rows


KEYS = ["debit", "credit", "debit_in_account_currency", "credit_in_account_currency", "balance"]


def output(rows):
    return [[str(r.get("account") or ""), r["posting_date"].isoformat() if r.get("posting_date") else "",
             r.get("voucher_no") or "", r.get("party") or "", r.get("against_voucher") or "",
             1 if r.get("is_total_row") else 0, [round(float(r.get(k) or 0), 2) for k in KEYS]] for r in rows]


cases, total = [], 0
for _ in range(count):
    start = datetime.date(2026, rng.randint(1, 8), 1)
    filters = {"company": "_C", "from_date": start,
               "to_date": start + datetime.timedelta(days=rng.randint(10, 150)),
               "categorize_by": rng.choice(CATEGORIES),
               "show_opening_entries": rng.choice([0, 0, 1]),
               "disable_opening_balance_calculation": rng.choice([0, 0, 0, 1]),
               "show_net_values_in_party_account": rng.choice([0, 1]),
               "include_dimensions": rng.choice([0, 1])}
    immutable["value"] = rng.choice([0, 0, 1])
    gl = entries()
    source = [{**r, "posting_date": r["posting_date"].isoformat()} for r in gl]
    wrapped = Dict(filters)
    data = ns["get_data_with_opening_closing"](wrapped, {}, [], [Dict(r) for r in gl])
    expected = output(ns["get_result_as_list"](data, wrapped))
    total += len(expected)
    cases.append({"filters": {**filters, "from_date": filters["from_date"].isoformat(),
                              "to_date": filters["to_date"].isoformat()},
                  "immutable": immutable["value"], "entries": source, "expected": expected})

with open(out, "w", encoding="utf-8", newline="\n") as f:
    f.write("[\n" + ",\n".join(json.dumps(c, separators=(",", ":")) for c in cases) + "\n]\n")
print(len(cases), total)
