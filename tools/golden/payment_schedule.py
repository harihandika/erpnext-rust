"""Golden test `erp_transactions::payment_schedule`: skenario acak dijalankan oleh kode Python asli
(`PaymentScheduleService`, `get_payment_term_details`, `get_due_date_from_template`) tanpa bench, lalu hasilnya
dibandingkan dengan Rust.

Fungsi tanggal (`getdate`, `add_to_date`, `add_days`, `add_months`, `get_first_day`, `get_last_day`) juga diambil
dari `frappe/utils/data.py`; hanya `relativedelta` yang ditiru (tanggal dipotong ke akhir bulan, seperti dateutil).

Pemakaian:
    python -I tools/golden/payment_schedule.py <frappe/frappe> <erpnext/erpnext> <file_keluaran.json> [jumlah] [seed]
"""

import calendar
import datetime
import json
import math
import os
import random
import sys
from decimal import MAX_PREC, ROUND_HALF_UP, Decimal, localcontext

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from frappe_stub import Dict, load_functions  # noqa: E402

frappe_dir, erpnext_dir, out_path = sys.argv[1:4]
COUNT = int(sys.argv[4]) if len(sys.argv) > 4 else 600
SEED = int(sys.argv[5]) if len(sys.argv) > 5 else 2026
TODAY = datetime.date(2026, 12, 23)

env = Dict(currency_precision=2, rounding="Banker's Rounding (legacy)", templates={}, allocate={})


class relativedelta:  # noqa: N801
    """Pengganti `dateutil.relativedelta` untuk years/months/weeks/days (urutan dan pemotongan sama)."""

    def __init__(self, years=0, months=0, weeks=0, days=0, hours=0, minutes=0, seconds=0):
        self.months = int(years) * 12 + int(months)
        self.delta = datetime.timedelta(weeks=weeks, days=days, hours=hours, minutes=minutes, seconds=seconds)

    def __radd__(self, other):
        total = other.year * 12 + other.month - 1 + self.months
        year, month = divmod(total, 12)
        day = min(other.day, calendar.monthrange(year, month + 1)[1])
        return other.replace(year=year, month=month + 1, day=day) + self.delta


class Thrown(Exception):
    pass


def throw(msg, *args, **kwargs):
    raise Thrown(str(msg))


class Row(Dict):
    """Baris anak Frappe: atribut yang tidak ada bernilai None."""

    def precision(self, field):
        return env.currency_precision

    def as_dict(self):
        return dict(self)

    def validate_from_to_dates(self, from_field, to_field):
        a, b = self.get(from_field), self.get(to_field)
        if a and b and ns["getdate"](b) < ns["getdate"](a):
            throw("Due Date must be after Discount Date")


class Doc(Row):
    def __init__(self, doctype, values):
        super().__init__(values)
        self.doctype = doctype
        self.docstatus = 0
        self.payment_schedule = [Row(r) for r in values.get("payment_schedule", [])]

    def append(self, table, value):
        row = Row(value)
        row.idx = len(self.get(table) or []) + 1
        if self.get(table) is None:
            self[table] = []
        self[table].append(row)
        return row

    def get_party(self):
        return "Customer", self.get("customer")

    @property
    def company_currency(self):
        return "IDR"


def get_doc(doctype, name):
    if doctype == "Payment Terms Template":
        return Dict(terms=[Row(t) for t in env.templates[name]])
    raise KeyError(doctype)


class DB:
    def get_value(self, doctype, name, field, *args, **kwargs):
        if doctype == "Payment Terms Template":
            return env.allocate.get(name)
        return None


frappe = Dict(
    throw=throw,
    _dict=Dict,
    db=DB(),
    get_doc=get_doc,
    get_single_value=lambda doctype, field: 0,
    get_system_settings=lambda key: env.rounding if key == "rounding_method" else None,
    bold=lambda x: x,
    flags=Dict(),
)
ns = {
    "frappe": frappe,
    "_": lambda msg, *a, **k: msg,
    "math": math,
    "datetime": datetime,
    "Decimal": Decimal,
    "MAX_PREC": MAX_PREC,
    "ROUND_HALF_UP": ROUND_HALF_UP,
    "localcontext": localcontext,
    "relativedelta": relativedelta,
    "DATE_FORMAT": "%Y-%m-%d",
    "DATETIME_FORMAT": "%Y-%m-%d %H:%M:%S.%f",
    "now_datetime": lambda: datetime.datetime.combine(TODAY, datetime.time(8)),
    "ParserError": ValueError,
    "parser": None,
}
load_functions(
    os.path.join(frappe_dir, "utils", "data.py"),
    ["flt", "cint", "cstr", "rounded", "_bankers_rounding_legacy", "_round_away_from_zero", "_bankers_rounding",
     "getdate", "get_datetime", "is_invalid_date_string", "add_to_date", "add_days", "add_months",
     "get_first_day", "get_last_day"],
    ns,
)
ns.update(
    get_party_account_currency=lambda party_type, party, company: "IDR",
    _refuse=lambda: throw("refused"),
    DateTimeLikeObject=object,
)
load_functions(
    os.path.join(erpnext_dir, "accounts", "services", "payment_schedule.py"),
    ["PaymentScheduleService", "_get_payment_terms", "get_payment_term_details", "get_due_date",
     "get_discount_date", "linked_order_has_payment_terms_template", "linked_order_has_payment_schedule"],
    ns,
)
load_functions(os.path.join(erpnext_dir, "accounts", "party.py"), ["get_due_date_from_template"], ns)

# ---------------------------------------------------------------------------------------------- skenario
rng = random.Random(SEED)
RULES = ["Day(s) after invoice date", "Day(s) after the end of the invoice month",
         "Month(s) after the end of the invoice month"]


def a_date():
    if rng.random() < 0.4:
        year = rng.choice([2026, 2027, 2028])
        month = rng.randrange(1, 13)
        return datetime.date(year, month, calendar.monthrange(year, month)[1] - rng.choice([0, 0, 1, 2]))
    return TODAY + datetime.timedelta(days=rng.randrange(-400, 400))


def a_term(name):
    term = {
        "payment_term": name if rng.random() < 0.7 else None,
        "description": rng.choice(["DP", "Pelunasan", None]),
        "invoice_portion": rng.choice([100.0, 50.0, 30.0, 33.33, 25.0, 12.5, 0.0]),
        "due_date_based_on": rng.choice(RULES + [None] * (1 if rng.random() < 0.1 else 0)),
        "credit_days": rng.choice([0, 7, 14, 30, 45, 60, 90]),
        "credit_months": rng.choice([0, 1, 2, 3, 12]),
        "mode_of_payment": rng.choice(["Cash", None]),
        "discount_type": rng.choice(["Percentage", "Amount", None]),
        "discount": rng.choice([0.0, 0.0, 2.0, 5.0, 100.0]),
        "discount_validity_based_on": rng.choice(RULES + [None]),
        "discount_validity": rng.choice([0, 3, 10, 1]),
    }
    return term


def money():
    return rng.choice([rng.randrange(0, 10**8) / 100, rng.randrange(0, 10**4) / 100, 1000.0, 0.01, 99.99])


def out_row(row):
    def conv(v):
        if isinstance(v, (datetime.date, datetime.datetime)):
            return v.isoformat()[:10]
        return v

    return {k: conv(v) for k, v in row.items() if k != "idx" or True}


cases = []
for n in range(COUNT):
    env.currency_precision = rng.choice([2] * 6 + [0, 3])
    env.rounding = rng.choice(["Banker's Rounding (legacy)"] * 3 + ["Banker's Rounding", "Commercial Rounding"])
    kind = rng.choice(["term"] * 3 + ["template_due"] * 2 + ["schedule"] * 7)
    if kind == "term":
        term = a_term("T")
        posting = a_date()
        bill = a_date() if rng.random() < 0.2 else None
        gt, bgt = money(), money()
        try:
            result = out_row(ns["get_payment_term_details"](Dict(term), posting, gt, bgt, bill))
            error = None
        except Thrown as e:
            result, error = None, str(e)
        cases.append({"kind": kind, "term": term, "posting_date": posting.isoformat(),
                      "bill_date": bill and bill.isoformat(), "grand_total": gt, "base_grand_total": bgt,
                      "precision": env.currency_precision, "rounding": env.rounding,
                      "result": result, "error": error})
        continue
    template_name = f"PTT-{n}"
    terms = [a_term(f"T{i}") for i in range(rng.choice([1, 1, 2, 3, 4]))]
    if kind == "template_due":
        env.templates[template_name] = terms
        posting = a_date()
        bill = a_date() if rng.random() < 0.3 else None
        due = ns["get_due_date_from_template"](template_name, posting, bill)
        cases.append({"kind": kind, "template": template_name, "terms": terms, "posting_date": posting.isoformat(),
                      "bill_date": bill and bill.isoformat(), "precision": env.currency_precision,
                      "rounding": env.rounding, "result": due.isoformat()})
        continue
    doctype = rng.choice(["Sales Invoice"] * 3 + ["Purchase Invoice"] * 2 + ["Sales Order", "Quotation",
                                                                              "Purchase Order"])
    for t in terms:
        if t["due_date_based_on"] is None:
            t["due_date_based_on"] = RULES[0]
    use_template = rng.random() < 0.55
    if use_template:
        portions = [rng.choice([50.0, 25.0, 33.33, 30.0]) for _ in terms]
        if rng.random() < 0.8:
            portions[-1] = round(100.0 - sum(portions[:-1]), 2)
        for t, p in zip(terms, portions):
            t["invoice_portion"] = p
        env.templates[template_name] = terms
        env.allocate[template_name] = rng.choice([0, 0, 1])
    conversion = rng.choice([1.0, 1.0, 15750.0, 0.7351, 16234.55])
    gt = money()
    doc = {
        "company": "Co",
        "customer": "Budi",
        "currency": "IDR" if conversion == 1.0 else "USD",
        "conversion_rate": conversion,
        "party_account_currency": rng.choice(["IDR", "USD"]) if conversion != 1.0 else "IDR",
        "grand_total": gt,
        "base_grand_total": round(gt * conversion, 2),
        "rounded_total": round(gt) if rng.random() < 0.5 else 0.0,
        "base_rounded_total": 0.0,
        "payment_terms_template": template_name if use_template else None,
        "items": [{"item_code": "X", "sales_order": None, "purchase_order": None, "prevdoc_docname": None}],
    }
    if doc["rounded_total"]:
        doc["base_rounded_total"] = round(doc["rounded_total"] * conversion, 2)
    date_field = "posting_date" if doctype.endswith("Invoice") else "transaction_date"
    doc[date_field] = a_date().isoformat()
    if rng.random() < 0.4:
        doc["due_date"] = a_date().isoformat()
    if doctype == "Purchase Invoice" and rng.random() < 0.3:
        doc["bill_date"] = a_date().isoformat()
    if doctype.endswith("Invoice") and rng.random() < 0.2:
        doc["write_off_amount"] = rng.choice([1.0, 0.5, 10.0])
        doc["base_write_off_amount"] = round(doc["write_off_amount"] * conversion, 2)
    if rng.random() < 0.15:
        doc["total_advance"] = rng.choice([100.0, 0.5, 1234.56])
    if doctype == "Sales Invoice" and rng.random() < 0.05:
        doc["is_pos"] = 1
    if rng.random() < 0.05:
        doc["is_opening"] = "Yes"
    if not use_template and rng.random() < 0.3:
        doc["payment_schedule"] = [
            {"idx": i + 1, "due_date": a_date().isoformat(),
             "invoice_portion": rng.choice([0.0, 50.0, 100.0]), "payment_amount": money(),
             "discount": rng.choice([0.0, 5.0]), "discount_date": a_date().isoformat()}
            for i in range(rng.choice([1, 2]))
        ]
    d = Doc(doctype, json.loads(json.dumps(doc)))
    service = ns["PaymentScheduleService"](d)
    error = None
    try:
        service.set_payment_schedule()
        service.validate_payment_schedule_amount()
    except Thrown as e:
        error = str(e)
    cases.append({
        "kind": kind, "doctype": doctype, "doc": doc, "terms": terms if use_template else [],
        "template": template_name if use_template else None,
        "allocate": env.allocate.get(template_name, 0) if use_template else 0,
        "precision": env.currency_precision, "rounding": env.rounding, "error": error,
        "payment_terms_template": d.get("payment_terms_template"),
        "result": [out_row(r) for r in d.get("payment_schedule") or []],
    })

with open(out_path, "w", encoding="utf-8", newline="\n") as f:
    json.dump(cases, f, indent=0, sort_keys=True)
    f.write("\n")
print(len(cases), "kasus;", sum(1 for c in cases if c.get("error")), "error")
