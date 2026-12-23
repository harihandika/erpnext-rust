"""Golden test Accounts Receivable/Payable terhadap `ReceivablePayableReport` ERPNext asli (saldo per voucher dari
Payment Ledger, retur, payment terms, future payments, umur, group by party).

Pemakaian: python tools/golden/receivable_report.py <folder frappe/frappe> <folder erpnext/erpnext> <keluaran> [jumlah] [seed]
"""

import ast
import datetime
import json
import math
import os
import random
import sys
from collections import OrderedDict
from decimal import MAX_PREC, ROUND_HALF_UP, Decimal, localcontext

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from frappe_stub import Dict, load_functions  # noqa: E402

frappe_dir, erpnext_dir, out = sys.argv[1], sys.argv[2], sys.argv[3]
count = int(sys.argv[4]) if len(sys.argv) > 4 else 200
rng = random.Random(int(sys.argv[5]) if len(sys.argv) > 5 else 11)

TODAY = datetime.date(2026, 12, 22)
PARTIES = {"Receivable": ("Customer", "Piutang - C"), "Payable": ("Supplier", "Hutang - C")}
VOUCHERS = {"Receivable": "Sales Invoice", "Payable": "Purchase Invoice"}


class FDict(Dict):
    """`frappe._dict.update` mengembalikan dirinya."""

    def update(self, *args, **kwargs):
        super().update(*args, **kwargs)
        return self


def getdate(value=None):
    if value is None:
        return TODAY
    return value if isinstance(value, datetime.date) else datetime.date.fromisoformat(value)


ns = {"math": math, "Decimal": Decimal, "MAX_PREC": MAX_PREC, "ROUND_HALF_UP": ROUND_HALF_UP,
      "localcontext": localcontext}
frappe = FDict(get_system_settings=lambda key: None, get_single_value=lambda *a: 0, throw=None, _dict=FDict)
ns["frappe"] = frappe
load_functions(os.path.join(frappe_dir, "utils", "data.py"),
               ["flt", "cint", "rounded", "_bankers_rounding_legacy", "_round_away_from_zero", "_bankers_rounding"], ns)


class Field:
    def __init__(self, name, query):
        self.name, self.query = name, query

    def __eq__(self, other):
        if self.name == "name" and isinstance(other, str):
            self.query["voucher"] = other
        return self

    def __and__(self, other):
        return self


class Table:
    def __init__(self, query):
        self.query = query

    def __getattr__(self, name):
        return Field(name, self.query)


class Query:
    """Pengganti query `get_payment_terms`: kembalikan jadwal voucher, diurutkan seperti `orderby`."""

    def __init__(self, state, schedules):
        self.state, self.schedules, self.orders = state, schedules, []

    def inner_join(self, *a):
        return self

    on = select = where = inner_join

    def orderby(self, field, order=None):
        self.orders.append((field.name, order))
        return self

    def run(self, as_dict=1):
        rows = [FDict(r) for r in self.schedules.get(self.state.get("voucher"), [])]
        for name, order in reversed(self.orders):
            rows.sort(key=lambda r: r[name], reverse=order == "desc")
        return rows


class QB:
    desc = "desc"

    def __init__(self):
        self.schedules, self.state = {}, {}

    def DocType(self, name):
        return Table(self.state)

    def from_(self, table):
        return Query(self.state, self.schedules)


qb = QB()
frappe.qb = qb
frappe.get_value = lambda *a, **k: "IDR"
ns.update(getdate=getdate, nowdate=lambda: TODAY.isoformat(), OrderedDict=OrderedDict, scrub=str.lower,
          cstr=lambda v: "" if v is None else str(v), _=lambda s: s)


def report_class(path):
    with open(path, encoding="utf-8") as f:
        tree = ast.parse(f.read())
    cls = next(n for n in tree.body if isinstance(n, ast.ClassDef) and n.name == "ReceivablePayableReport")
    wanted = [n for n in cls.body if isinstance(n, ast.FunctionDef) and n.name != "__init__"]
    for n in wanted:
        n.decorator_list = []
    node = ast.ClassDef(name="Report", bases=[], keywords=[], body=wanted, decorator_list=[], type_params=[])
    module = ast.Module(body=[ast.ImportFrom("__future__", [ast.alias("annotations")], 0), node], type_ignores=[])
    scope = dict(ns)
    exec(compile(ast.fix_missing_locations(module), path, "exec"), scope)
    return scope["Report"]


Report = report_class(os.path.join(erpnext_dir, "accounts", "report", "accounts_receivable", "accounts_receivable.py"))


def day(low, high):
    return TODAY - datetime.timedelta(days=rng.randint(low, high))


def ledger_row(voucher_type, voucher_no, against_type, against_no, party, posting, amount, account_type):
    party_type, account = PARTIES[account_type]
    return FDict(voucher_type=voucher_type, voucher_no=voucher_no, against_voucher_type=against_type,
                against_voucher_no=against_no, party_type=party_type, party=party, account=account,
                posting_date=posting, account_currency="IDR", amount=float(amount),
                amount_in_account_currency=float(amount), cost_center=None, project=None, remarks=None)


def scenario(index):
    invoices, schedules, ledger, payments = [], {}, [], []
    number = 0
    account_type = rng.choice(["Receivable", "Payable"])
    doctype = VOUCHERS[account_type]

    def line(voucher_type, voucher_no, against_type, against_no, party, posting, amount):
        ledger.append(ledger_row(voucher_type, voucher_no, against_type, against_no, party, posting, amount,
                                 account_type))
    for i in range(rng.randint(1, 5)):
        party = rng.choice(["Ani", "Budi", "Citra"])
        name = f"INV-{i}"
        posting = day(1, 200)
        total = rng.randint(1, 100) * 1000
        terms = rng.choice([0, 1, 2, 3])
        dues = sorted(posting + datetime.timedelta(days=d) for d in rng.sample(range(0, 150), max(terms, 1)))
        bill = posting - datetime.timedelta(days=rng.randint(0, 60))
        invoices.append({"name": name, "posting_date": posting, "due_date": dues[-1], "is_return": 0,
                         "return_against": None, "customer": party,
                         "bill_date": bill if rng.random() < 0.7 else None,
                         "bill_no": rng.choice([None, f"B-{index}-{i}"])})
        rows, left = [], total
        for t in range(terms):
            amount = left if t == terms - 1 else rng.randint(0, left // 1000) * 1000
            left -= amount
            rows.append({"due_date": dues[t], "payment_term": rng.choice([None, "Termin " + str(t)]),
                         "description": None, "payment_amount": float(amount),
                         "base_payment_amount": float(amount), "paid_amount": 0.0, "base_paid_amount": 0.0,
                         "discounted_amount": 0.0, "party_account_currency": "IDR", "currency": "IDR",
                         "conversion_rate": 1.0, "total_advance": 0.0})
        schedules[name] = rows
        line(doctype, name, doctype, name, party, posting, total)
        credited = None
        if rng.random() < 0.2:
            credited = f"RET-{i}"
            returned = day(0, (TODAY - posting).days)
            invoices.append({"name": credited, "posting_date": returned, "due_date": returned, "is_return": 1,
                             "return_against": name, "customer": party, "bill_date": None, "bill_no": None})
            line(doctype, credited, doctype, name, party, returned, -rng.randint(1, total // 1000) * 1000)
        for _ in range(rng.randint(0, 3)):
            number += 1
            voucher = f"PAY-{number}"
            paid_on = day(0, (TODAY - posting).days)
            amount = rng.randint(1, total // 1000 + 3) * 1000
            against = credited if credited and rng.random() < 0.2 else name
            line("Payment Entry", voucher, doctype, against, party, paid_on, -amount)
            payments.append({"name": voucher, "posting_date": paid_on, "party": party, "invoice": against,
                             "amount": float(amount), "reference_no": f"REF{number}"})
        if rng.random() < 0.15:
            number += 1
            voucher = f"ADV-{number}"
            line("Payment Entry", voucher, "Payment Entry", voucher, party, day(0, 100),
                 -rng.randint(1, 20) * 1000)
    report_date = TODAY if rng.random() < 0.5 else day(0, 90)
    ageing = ["Posting Date", "Due Date"] + (["Supplier Invoice Date"] if account_type == "Payable" else [])
    filters = {"company": "_C", "report_date": report_date,
               "age_as_on": "Report Date",
               "ageing_based_on": rng.choice(ageing),
               "based_on_payment_terms": rng.choice([0, 1, 1]),
               "group_by_party": rng.choice([0, 0, 1]),
               "show_future_payments": rng.choice([0, 1])}
    return account_type, filters, invoices, schedules, ledger, payments


def run(account_type, filters, invoices, schedules, ledger, payments):
    report = Report()
    report.filters = FDict(filters)
    report.account_type = account_type
    report.company_currency = "IDR"
    report.currency_precision = 2
    report.ranges = ["30", "60", "90", "120"]
    report.range_numbers = [1, 2, 3, 4, 5]
    report.age_as_on = filters["report_date"]
    report.voucher_balance = OrderedDict()
    report.invoices = set()
    report.sales_person_records = None
    report.advance_payment_doctypes = []
    report.err_journals = []
    report.data = []
    report.get_party_details = lambda party: {}
    if filters["group_by_party"]:
        report.previous_party = ""
        report.total_row_map = {}
    report_date = filters["report_date"]
    issued = [v for v in invoices if v["posting_date"] <= report_date]
    extra = ["bill_no", "bill_date"] if account_type == "Payable" else []
    report.invoice_details = {
        v["name"]: FDict({k: v[k] for k in ["name", "due_date", "is_return", *extra]}) for v in issued}
    report.return_entries = {v["name"]: v["return_against"] for v in issued if v["is_return"]}
    report.future_payments = {}
    for p in payments:
        if p["posting_date"] > report_date:
            report.future_payments.setdefault((p["invoice"], p["party"]), []).append(
                FDict(future_amount=p["amount"], future_amount_in_base_currency=p["amount"],
                     future_ref=p["reference_no"], future_date=p["posting_date"]))
    qb.schedules = schedules
    rows = [FDict(r) for r in ledger if r["posting_date"] <= report_date]
    order = (lambda r: (r.party, r.posting_date)) if filters["group_by_party"] else (
        lambda r: (r.posting_date, r.party))
    rows.sort(key=order)
    for row in rows:
        report.init_voucher_balance(row)
    for row in rows:
        report.update_voucher_balance(row)
    report.build_data()
    return report.data


KEYS = ["invoiced", "paid", "credit_note", "outstanding", "range0", "range1", "range2", "range3", "range4",
        "range5", "future_amount", "remaining_balance"]


def output(data):
    rows = []
    for r in data:
        if not r.get("party"):
            continue
        due = r.get("due_date")
        # baris kelebihan bayar per termin: due date Python bergantung urutan `pop`, tidak dibandingkan
        rows.append([r["party"], r.get("voucher_no") or "",
                     due.isoformat() if due and r.get("invoiced") else "",
                     [float(ns["flt"](r.get(k), 2)) for k in KEYS]])
    return sorted(rows)


def plain(value):
    if isinstance(value, datetime.date):
        return value.isoformat()
    if isinstance(value, dict):
        return {k: plain(v) for k, v in value.items()}
    if isinstance(value, list):
        return [plain(v) for v in value]
    return value


cases, total = [], 0
for index in range(count):
    account_type, filters, invoices, schedules, ledger, payments = scenario(index)
    expected = output(run(account_type, filters, invoices, {k: list(v) for k, v in schedules.items()}, ledger,
                          payments))
    total += len(expected)
    cases.append(plain({"account_type": account_type, "filters": filters, "invoices": invoices,
                        "schedules": schedules, "ledger": [dict(r) for r in ledger], "payments": payments,
                        "expected": expected}))

with open(out, "w", encoding="utf-8", newline="\n") as f:
    f.write("[\n" + ",\n".join(json.dumps(c, separators=(",", ":")) for c in cases) + "\n]\n")
print(len(cases), total)
