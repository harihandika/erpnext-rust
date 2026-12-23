"""Golden test pembacaan data laporan terhadap ERPNext asli, dengan query builder tiruan (`fake_qb.py`):

- daftar periode (`get_period_list`);
- saldo pembuka Trial Balance dari Account Closing Balance dan GL (`get_opening_balances`);
- Balance Sheet utuh: GL dan Account Closing Balance, provisional Profit / Loss, unclosed, pesan.

Pemakaian: python tools/golden/report_data.py <folder frappe/frappe> <folder erpnext/erpnext> <folder keluaran>
           [jumlah] [seed]
"""

import calendar
import datetime
import functools
import json
import math
import os
import random
import re
import sys
import types
from decimal import MAX_PREC, ROUND_HALF_UP, Decimal, localcontext

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from fake_qb import QB, Db, Max, Sum, exists  # noqa: E402
from frappe_stub import Dict, load_functions  # noqa: E402

frappe_dir, erpnext_dir, out_dir = sys.argv[1], sys.argv[2], sys.argv[3]
count = int(sys.argv[4]) if len(sys.argv) > 4 else 80
rng = random.Random(int(sys.argv[5]) if len(sys.argv) > 5 else 23)
report_dir = os.path.join(erpnext_dir, "accounts", "report")

db, settings = {}, {}
D = datetime.date


def getdate(value):
    return value if isinstance(value, D) else D.fromisoformat(value)


def add_days(value, days):
    return getdate(value) + datetime.timedelta(days=days)


def add_months(value, months):
    value = getdate(value)
    month = value.month - 1 + months
    year, month = value.year + month // 12, month % 12 + 1
    return D(year, month, min(value.day, calendar.monthrange(year, month)[1]))


def formatdate(value, fmt):
    return getdate(value).strftime({"YYYY": "%Y", "MMM YY": "%b %y", "MMM YYYY": "%b %Y"}[fmt])


def get_fiscal_year(date, company=None, **kwargs):
    for fy in db["Fiscal Year"]:
        if fy["year_start_date"] <= getdate(date) <= fy["year_end_date"]:
            return fy["name"], fy["year_start_date"], fy["year_end_date"]
    raise ValueError(f"tidak ada tahun buku untuk {date}")


def get_fiscal_year_data(first, last):
    years = {fy["name"]: fy for fy in db["Fiscal Year"]}
    start, end = years[first]["year_start_date"], years[last]["year_end_date"]
    inside = [y for y in db["Fiscal Year"] if y["year_start_date"] >= start and y["year_end_date"] <= end]
    return Dict(year_start_date=min((y["year_start_date"] for y in inside), default=None),
                year_end_date=max((y["year_end_date"] for y in inside), default=None))


def throw(message, *args, **kwargs):
    raise ValueError(message)


fake_db = Db(db)
frappe = Dict(_dict=Dict, db=fake_db, qb=QB(db), throw=throw, get_system_settings=lambda key: None,
              get_single_value=lambda doctype, field: settings.get(field, 0),
              get_cached_value=lambda doctype, name, field: next(
                  r.get(field) for r in db[doctype] if r["name"] == name))

# `from frappe.desk.reportview import build_match_conditions` di dalam fungsi
for module in ("frappe", "frappe.desk", "frappe.desk.reportview"):
    sys.modules[module] = types.ModuleType(module)
sys.modules["frappe.desk.reportview"].build_match_conditions = lambda doctype: None

base = {"math": math, "Decimal": Decimal, "MAX_PREC": MAX_PREC, "ROUND_HALF_UP": ROUND_HALF_UP,
        "localcontext": localcontext, "frappe": frappe}
load_functions(os.path.join(frappe_dir, "utils", "data.py"),
               ["flt", "cint", "rounded", "_bankers_rounding_legacy", "_round_away_from_zero", "_bankers_rounding"],
               base)
base.update(_=lambda s: s, cstr=lambda v: "" if v is None else str(v), get_zero_cutoff=lambda c: 0.005,
            functools=functools, re=re, getdate=getdate, add_days=add_days, add_months=add_months,
            get_first_day=lambda v: getdate(v).replace(day=1), formatdate=formatdate,
            get_fiscal_year=get_fiscal_year, Sum=Sum, Max=Max, ExistsCriterion=exists,
            get_accounting_dimensions=lambda **k: [], has_gl_entry_restrictions=lambda: False,
            build_match_conditions=lambda doctype: None,
            get_dimension_filter_condition=lambda field, values, doctype: field.isin(values),
            validate_date_range=lambda filters: None)

fs = dict(base)
load_functions(os.path.join(report_dir, "financial_statements.py"),
               ["get_period_list", "validate_fiscal_year", "validate_dates", "get_label",
                "set_gl_entries_by_account", "get_accounting_entries", "apply_additional_conditions",
                "get_account_filter_query", "filter_accounts", "sort_accounts", "filter_out_zero_value_rows",
                "get_period_keys_for_total", "is_dimension_grouped", "_matches_dimension_value",
                "calculate_values", "accumulate_values_into_parents", "prepare_data", "add_total_row"], fs)
fs["get_fiscal_year_data"] = get_fiscal_year_data
bs = dict(fs)
load_functions(os.path.join(report_dir, "balance_sheet", "balance_sheet.py"),
               ["get_provisional_profit_loss", "set_provisional_profit_loss_labels", "get_unclosed_profit_loss",
                "check_opening_balance", "get_total_row"], bs)
tb = dict(base)
load_functions(os.path.join(report_dir, "trial_balance", "trial_balance.py"),
               ["get_opening_balances", "get_rootwise_opening_balances", "get_opening_balance"], tb)


def plain(value):
    if isinstance(value, D):
        return value.isoformat()
    if isinstance(value, dict):
        return {k: plain(v) for k, v in value.items()}
    if isinstance(value, list):
        return [plain(v) for v in value]
    return value


def clean(value):
    return round(float(value or 0), 3) + 0.0


def write(name, cases):
    with open(os.path.join(out_dir, name), "w", encoding="utf-8", newline="\n") as f:
        f.write("[\n" + ",\n".join(json.dumps(plain(c), separators=(",", ":")) for c in cases) + "\n]\n")


def year(name, start, end):
    return {"name": name, "year_start_date": start, "year_end_date": end, "disabled": 0}


# -- daftar periode ------------------------------------------------------------------------------------------------

IRREGULAR = [year("2023-24", D(2023, 4, 1), D(2024, 3, 31)), year("2024-25", D(2024, 4, 1), D(2025, 3, 31)),
             year("2025S", D(2025, 4, 1), D(2025, 12, 31)), year("2026", D(2026, 1, 1), D(2026, 12, 31)),
             year("2027", D(2027, 1, 1), D(2027, 12, 31))]


def period_case():
    db.clear()
    db["Fiscal Year"] = IRREGULAR
    first, last = sorted(rng.sample(range(len(IRREGULAR)), 2)) if rng.random() < 0.7 else [rng.randrange(5)] * 2
    filters = {"filter_based_on": rng.choice(["Fiscal Year", "Date Range"]),
               "periodicity": rng.choice(["Yearly", "Half-Yearly", "Quarterly", "Monthly"]),
               "from_fiscal_year": IRREGULAR[first]["name"], "to_fiscal_year": IRREGULAR[last]["name"]}
    start = D(2023, 4, 1) + datetime.timedelta(days=rng.randint(0, 1400))
    end = min(start + datetime.timedelta(days=rng.randint(0, 700)), D(2027, 12, 31))
    filters.update(period_start_date=start, period_end_date=end)
    accumulated = rng.choice([0, 1])
    periods = fs["get_period_list"](
        filters["from_fiscal_year"], filters["to_fiscal_year"], start, end, filters["filter_based_on"],
        filters["periodicity"], accumulated_values=accumulated, company="_C")
    keys = ["key", "label", "from_date", "to_date", "year_start_date", "year_end_date", "to_date_fiscal_year",
            "from_date_fiscal_year_start_date"]
    return {"filters": filters, "accumulated": accumulated, "expected": [[p[k] for k in keys] for p in periods]}


# -- saldo pembuka dan Balance Sheet -------------------------------------------------------------------------------

CALENDAR = [year(str(y), D(y, 1, 1), D(y, 12, 31)) for y in (2024, 2025, 2026)]
ROOTS = [("Asset", "Balance Sheet"), ("Liability", "Balance Sheet"), ("Equity", "Balance Sheet"),
         ("Income", "Profit and Loss"), ("Expense", "Profit and Loss")]
WORDS = ["Kas", "Bank", "Piutang", "Sewa", "Gaji", "Modal", "Laba", "Aset", "Utang", "Jual", "Pajak", "Biaya"]


def chart(index, company):
    """Akun dalam urutan `lft`, dengan `lft`/`rgt` pohon."""
    accounts, clock = [], [0]

    def add(parent, root_type, report_type, level):
        label = f"{rng.choice(WORDS)} {len(accounts) + 1} ~{index}"
        is_group = 1 if level == 0 or (level == 1 and rng.random() < 0.4) else 0
        clock[0] += 1
        account = {"name": label, "account_name": label, "account_number": "", "parent_account": parent,
                   "root_type": root_type, "report_type": report_type, "is_group": is_group,
                   "include_in_gross": 0, "account_type": "", "company": company, "lft": clock[0]}
        accounts.append(account)
        if is_group:
            for _ in range(rng.randint(1, 2)):
                add(label, root_type, report_type, level + 1)
        clock[0] += 1
        account["rgt"] = clock[0]

    for root_type, report_type in ROOTS:
        add(None, root_type, report_type, 0)
    return accounts


def money():
    return float(rng.choice([100, 250, 400, 1000, 1500]))


def sides():
    return (money(), 0.0) if rng.random() < 0.5 else (0.0, money())


def ledger_fields(company, account):
    debit, credit = sides()
    return {"company": company, "account": account, "debit": debit, "credit": credit,
            "debit_in_account_currency": debit, "credit_in_account_currency": credit, "account_currency": "IDR",
            "finance_book": rng.choice(["", "", "", "FB1", "FB2"]), "cost_center": rng.choice(["", "CC1", "CC2"]),
            "project": ""}


def ledger_case(index):
    company = f"_C{index}"
    db.clear()
    db["Fiscal Year"] = CALENDAR
    default_book = rng.choice(["", "FB1"])
    db["Company"] = [{"name": company, "default_finance_book": default_book, "default_currency": "IDR"}]
    db["Finance Book"] = [{"name": "FB1"}, {"name": "FB2"}]
    accounts = chart(index, company)
    db["Account"] = accounts
    leaves = [a["name"] for a in accounts if not a["is_group"]]
    gl = []
    for i in range(rng.randint(3, 25)):
        posting = D(2024, 1, 1) + datetime.timedelta(days=rng.randint(0, 1095))
        gl.append({**ledger_fields(company, rng.choice(leaves)), "posting_date": posting,
                   "fiscal_year": str(posting.year), "is_cancelled": 1 if rng.random() < 0.08 else 0,
                   "is_opening": "Yes" if rng.random() < 0.08 else "No",
                   "voucher_type": "Period Closing Voucher" if rng.random() < 0.08 else "Journal Entry"})
    db["GL Entry"] = gl
    ends = rng.sample([D(2024, 12, 31), D(2025, 6, 30), D(2025, 12, 31), D(2026, 3, 31)], rng.choice([0, 1, 1, 2]))
    vouchers, closing = [], []
    for n, end in enumerate(sorted(ends)):
        name = f"PCV-{index}-{n}"
        vouchers.append({"name": name, "company": company, "period_end_date": end,
                         "docstatus": 2 if rng.random() < 0.1 else 1})
        for _ in range(rng.randint(1, 8)):
            closing.append({**ledger_fields(company, rng.choice(leaves)), "closing_date": end,
                            "period_closing_voucher": name,
                            "is_period_closing_voucher_entry": 1 if rng.random() < 0.3 else 0})
    db["Period Closing Voucher"] = vouchers
    db["Account Closing Balance"] = closing
    settings.clear()
    settings.update(ignore_account_closing_balance=rng.choice([0, 0, 0, 1]),
                    ignore_is_opening_check_for_reporting=rng.choice([0, 0, 1]))

    book = {}
    if rng.random() < 0.25:
        book["finance_book"] = rng.choice(["FB1", "FB2"])
    if rng.random() < 0.3:
        book["include_default_book_entries"] = 1
        if default_book and book.get("finance_book") not in (None, default_book):
            del book["finance_book"]
    if rng.random() < 0.2:
        book["cost_center"] = ["CC1"]

    # saldo pembuka Trial Balance
    fiscal = rng.choice([2025, 2026])
    from_date = D(fiscal, rng.choice([1, 1, 4, 7, 9]), 1)
    trial = {"company": company, "fiscal_year": str(fiscal), "from_date": from_date,
             "to_date": D(fiscal, 12, 31), "year_start_date": D(fiscal, 1, 1),
             "with_period_closing_entry_for_opening": rng.choice([0, 1]),
             "show_unclosed_fy_pl_balances": rng.choice([0, 0, 1]), **book}
    opening = tb["get_opening_balances"](Dict(trial), settings["ignore_is_opening_check_for_reporting"])
    opening = {k: [clean(v["opening_debit"]), clean(v["opening_credit"])] for k, v in opening.items()}

    # Balance Sheet
    first, last = sorted([rng.choice([2024, 2025, 2026]), rng.choice([2025, 2026])])
    statement = {"company": company, "filter_based_on": "Fiscal Year", "from_fiscal_year": str(first),
                 "to_fiscal_year": str(last), "periodicity": rng.choice(["Yearly", "Half-Yearly", "Quarterly"]),
                 "accumulated_values": rng.choice([0, 1, 1]), "show_zero_values": rng.choice([0, 0, 1]), **book}
    periods = fs["get_period_list"](str(first), str(last), None, None, "Fiscal Year", statement["periodicity"],
                                    company=company)
    filters = Dict(statement, period_start_date=periods[0]["year_start_date"])
    sections = []
    for root_type, must in (("Asset", "Debit"), ("Liability", "Credit"), ("Equity", "Credit")):
        tree, by_name, children = fs["filter_accounts"](
            [Dict(a) for a in accounts if a["root_type"] == root_type])
        entries = {}
        for root in [a for a in accounts if a["root_type"] == root_type and not a["parent_account"]]:
            fs["set_gl_entries_by_account"](company, None, periods[-1]["to_date"], filters, entries, root["lft"],
                                            root["rgt"], root_type=root_type)
        fs["calculate_values"](by_name, entries, periods, filters.accumulated_values, False)
        fs["accumulate_values_into_parents"](tree, by_name, periods)
        data = fs["prepare_data"](tree, must, periods, "IDR", filters.accumulated_values)
        data = fs["filter_out_zero_value_rows"](data, children, filters.show_zero_values)
        if data:
            fs["add_total_row"](data, root_type, must, periods, "IDR")
        sections.append(data)
    asset, liability, equity = sections
    provisional, total_credit = bs["get_provisional_profit_loss"](
        asset, liability, equity, periods, company, "IDR", accumulated_values=filters.accumulated_values)
    message, unclosed = bs["check_opening_balance"](asset, liability, equity)
    data = [*asset, *liability, *equity]
    if unclosed and filters.accumulated_values:
        data.append(bs["get_unclosed_profit_loss"](unclosed, provisional, periods, "IDR"))
    if provisional:
        data.append(provisional)
    if total_credit:
        data.append(total_credit)
    keys = [p.key for p in periods] + ["total", "opening_balance"]
    expected = [[r.get("account") or "", [clean(r.get(k)) for k in keys]] for r in data]

    return {"company": company, "default_finance_book": default_book, "settings": dict(settings),
            "accounts": accounts, "gl": gl, "vouchers": vouchers, "closing": closing, "trial": trial,
            "opening": opening, "statement": statement, "keys": keys, "message": message, "expected": expected}


write("period_list.json", [period_case() for _ in range(count * 2)])
cases = [ledger_case(i) for i in range(count)]
write("report_data.json", cases)
print(len(cases), sum(len(c["expected"]) for c in cases), sum(len(c["opening"]) for c in cases),
      sum(1 for c in cases if c["message"]))
