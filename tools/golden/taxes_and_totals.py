"""Golden test `erp_transactions::taxes_and_totals`: skenario acak dihitung oleh kelas Python asli
`calculate_taxes_and_totals` (tanpa bench), lalu hasilnya dibandingkan dengan Rust.

Pemakaian:
    python tools/golden/taxes_and_totals.py <frappe/frappe> <erpnext/erpnext> <file_keluaran.json> [jumlah] [seed]
"""

import json
import math
import os
import random
import sys
from decimal import MAX_PREC, ROUND_HALF_UP, Decimal, localcontext

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from frappe_stub import Dict, load_functions  # noqa: E402

frappe_dir, erpnext_dir, out_path = sys.argv[1:4]
COUNT = int(sys.argv[4]) if len(sys.argv) > 4 else 1500
SEED = int(sys.argv[5]) if len(sys.argv) > 5 else 2026


def load_doctype(path):
    with open(os.path.join(erpnext_dir, path), encoding="utf-8") as f:
        return {d["fieldname"]: d for d in json.load(f)["fields"] if d.get("fieldname")}


PARENTS = {
    "Sales Invoice": ("accounts", "sales_invoice", "Sales Taxes and Charges"),
    "Sales Order": ("selling", "sales_order", "Sales Taxes and Charges"),
    "Quotation": ("selling", "quotation", "Sales Taxes and Charges"),
    "Purchase Invoice": ("accounts", "purchase_invoice", "Purchase Taxes and Charges"),
    "Purchase Order": ("buying", "purchase_order", "Purchase Taxes and Charges"),
}
METAS = {}
for doctype, (module, folder, _) in PARENTS.items():
    METAS[doctype] = {
        "": load_doctype(f"{module}/doctype/{folder}/{folder}.json"),
        "items": load_doctype(f"{module}/doctype/{folder}_item/{folder}_item.json"),
    }
    tax = "sales_taxes_and_charges" if "Sales" in PARENTS[doctype][2] else "purchase_taxes_and_charges"
    METAS[doctype]["taxes"] = load_doctype(f"accounts/doctype/{tax}/{tax}.json")
    METAS[doctype]["advances"] = load_doctype("accounts/doctype/sales_invoice_advance/sales_invoice_advance.json")

NUMERIC = ("Currency", "Float", "Percent")
env = Dict(currency_precision=2, rounding="Banker's Rounding (legacy)", smallest=0.0)


def precision_of(doctype, table, field):
    df = METAS[doctype][table].get(field, {})
    if df.get("precision"):
        return int(df["precision"])
    if df.get("fieldtype") == "Currency":
        return env.currency_precision
    return 3


class Row:
    """Dokumen atau baris anak tiruan: field yang tidak diisi bernilai None, seperti Document Frappe."""

    def __init__(self, doctype, table, values=None):
        self.__dict__["_doctype"] = doctype
        self.__dict__["_table"] = table
        self.__dict__["flags"] = Dict()
        self.__dict__.update(values or {})

    def __getattr__(self, name):
        if name.startswith("__"):
            raise AttributeError(name)
        return None

    def get(self, key, default=None):
        value = getattr(self, key, None)
        return default if value is None else value

    def set(self, key, value):
        setattr(self, key, value)

    def precision(self, field, row=None):
        table = self._table
        if isinstance(row, Row):
            table = row._table
        elif isinstance(row, str):
            table = row
        return precision_of(self._doctype, table, field)


class Meta:
    def __init__(self, doctype):
        self.doctype = doctype

    def get_field(self, name):
        return METAS[self.doctype][""].get(name)

    def has_field(self, name):
        return name in METAS[self.doctype][""]

    def get_translated_label(self, name):
        return "Exchange Rate"


class Docstatus(int):
    def is_cancelled(self):
        return self == 2


class Doc(Row):
    def __init__(self, doctype, values):
        super().__init__(doctype, "", values)
        self.doctype = doctype
        self.meta = Meta(doctype)
        self.flags = Dict()
        self.docstatus = Docstatus(0)

    def round_floats_in(self, row, fieldnames=None, do_not_round_fields=None):
        if not fieldnames:
            fieldnames = [f for f, df in METAS[self.doctype][row._table].items() if df.get("fieldtype") in NUMERIC]
        for f in fieldnames:
            if do_not_round_fields and f in do_not_round_fields:
                continue
            row.set(f, ns["flt"](row.get(f), row.precision(f), env.rounding))

    def get_doc_before_save(self):
        return None

    def is_rounded_total_disabled(self):
        return self.disable_rounded_total

    def is_internal_transfer(self):
        return bool(self.internal)

    def get_formatted(self, field):
        return str(self.get(field))

    def append(self, key, value):
        self.get(key).append(Row(self.doctype, key, value))


class Chain:
    """Pengganti `frappe.qb`: semua operasi mengembalikan dirinya; `run` mengembalikan diskon retur."""

    def __getattr__(self, name):
        return self

    def __call__(self, *args, **kwargs):
        return self

    def __eq__(self, other):
        return self

    def __and__(self, other):
        return self

    def run(self, **kwargs):
        return [{"total_return_discount": env.previous_return_discount}]


class Thrown(Exception):
    pass


def throw(msg, *args, **kwargs):
    raise Thrown(str(msg))


class DB:
    def get_value(self, doctype, name, field, cache=False, as_dict=False):
        if doctype == "Currency":
            return env.smallest
        return None

    def get_single_value(self, *args):
        return 0


def cached_value(doctype, name, field):
    if isinstance(field, list):
        return [0, "Co"]
    if doctype == "Item Tax Template" and field == "company":
        return "Co"
    return "Co" if field == "company" else "IDR"


frappe = Dict(
    flags=Dict(),
    throw=throw,
    msgprint=lambda *a, **k: None,
    qb=Chain(),
    db=DB(),
    get_system_settings=lambda key: env.rounding if key == "rounding_method" else None,
    get_single_value=lambda doctype, field: env.round_row_wise,
    parse_json=lambda v: json.loads(v) if isinstance(v, str) else v,
    get_cached_value=cached_value,
    get_cached_doc=lambda doctype, name: env.templates[name] if doctype == "Item Tax Template" else Dict(name=name),
    get_hooks=lambda *a, **k: {},
    bold=lambda x: x,
    _dict=Dict,
)

ns = {
    "frappe": frappe,
    "_": lambda msg, *a, **k: msg,
    "math": math,
    "json": json,
    "Decimal": Decimal,
    "MAX_PREC": MAX_PREC,
    "ROUND_HALF_UP": ROUND_HALF_UP,
    "localcontext": localcontext,
}
load_functions(
    os.path.join(frappe_dir, "utils", "data.py"),
    ["flt", "cint", "rounded", "_bankers_rounding_legacy", "_round_away_from_zero", "_bankers_rounding",
     "remainder", "round_based_on_smallest_currency_fraction"],
    ns,
)
ns.update(
    scrub=lambda s: s.replace(" ", "_").replace("-", "_").lower(),
    throw=throw,
    erpnext=Dict(get_company_currency=lambda company: "IDR"),
    functions=Chain(),
    NOT_APPLICABLE_TAX="N/A",
    get_link_to_form=lambda a, b: b,
    get_round_off_applicable_accounts=lambda company, accounts, doc=None: env.round_off,
    get_applied_pricing_rules=lambda rules: ["rule"] if rules else [],
    get_effective_base_rate=lambda item, rate: rate,
    remove_shipping_charges=lambda doc: False,
    deprecated=lambda *a: lambda f: f,
    get_itemised_tax_breakup_html=lambda doc: None,
)


def apply_pricing_rule_margin(rule, item, doc):
    item.margin_type, item.margin_rate_or_amount = item._rule_margin


ns["apply_pricing_rule_margin"] = apply_pricing_rule_margin
ns["parse_json"] = frappe.parse_json
load_functions(os.path.join(erpnext_dir, "stock", "get_item_details.py"), ["_get_item_tax_map"], ns)
load_functions(os.path.join(erpnext_dir, "buying", "doctype", "buying_settings", "buying_settings.py"),
               ["get_billed_qty", "get_billed_stock_qty", "bills_rejected_quantity"], ns)
ns["bills_rejected_quantity"] = lambda doc: False
load_functions(os.path.join(erpnext_dir, "accounts", "services", "taxes.py"),
               ["validate_conversion_rate", "validate_taxes_and_charges", "validate_inclusive_tax"], ns)
load_functions(os.path.join(erpnext_dir, "controllers", "taxes_and_totals.py"),
               ["calculate_taxes_and_totals", "remove_discount", "remove_margin", "get_rate_with_margin",
                "ignore_item_wise_tax_details"], ns)

# ---------------------------------------------------------------------------------------------- skenario
rng = random.Random(SEED)
ACCOUNTS = ["PPN", "PPh", "Ongkir", "Layanan", "Cukai"]


def money(limit=10**6, digits=2, sign=1):
    return sign * rng.randrange(0, limit * 10**digits) / 10**digits


def maybe(p, value, other=0.0):
    return value() if rng.random() < p else other


def scenario():
    doctype = rng.choice(["Sales Invoice"] * 4 + ["Purchase Invoice"] * 2 + ["Sales Order", "Purchase Order", "Quotation"])
    buying = doctype.startswith("Purchase")
    sales_invoice = doctype == "Sales Invoice"
    invoice = doctype.endswith("Invoice")
    env.currency_precision = rng.choice([2] * 8 + [0, 3])
    env.rounding = rng.choice(["Banker's Rounding (legacy)"] * 3 + ["Banker's Rounding", "Commercial Rounding"])
    env.smallest = rng.choice([0.0, 0.0, 0.05, 1.0, 0.01, 100.0])
    env.round_row_wise = int(rng.random() < 0.25)
    env.round_off = rng.sample(ACCOUNTS, 1) if rng.random() < 0.08 else []
    env.previous_return_discount = 0
    env.templates = {}
    is_return = invoice and rng.random() < 0.15
    sign = -1 if is_return else 1
    foreign = rng.random() < 0.3
    conversion = rng.choice([15750.0, 16234.55, 0.7351, 1.0833]) if foreign else 1.0

    doc = {
        "company": "Co",
        "currency": "USD" if foreign else "IDR",
        "conversion_rate": conversion,
        "apply_discount_on": rng.choice(["Grand Total", "Net Total", "Grand Total", ""]),
        "is_return": int(is_return),
        "return_against": "INV-1" if is_return and rng.random() < 0.6 else "",
        "disable_rounded_total": int(rng.random() < 0.3),
        "discount_amount": 0.0,
        "additional_discount_percentage": 0.0,
    }
    if doc["apply_discount_on"]:
        roll = rng.random()
        if roll < 0.2:
            doc["additional_discount_percentage"] = rng.choice([5.0, 10.0, 12.5, 33.333, 100.0])
        elif roll < 0.4:
            doc["discount_amount"] = sign * rng.choice([money(1000), money(50), 1.0, 0.01, 7.77])
        if doc["apply_discount_on"] == "Grand Total" and sales_invoice and rng.random() < 0.08:
            doc["is_cash_or_non_trade_discount"] = 1
    if doc["return_against"] and rng.random() < 0.3:
        env.previous_return_discount = money(100)

    items = []
    used_templates = rng.random() < 0.25
    for n in range(rng.choice([1, 1, 2, 2, 3, 4, 6])):
        item = {
            "idx": n + 1,
            "qty": sign * rng.choice([1.0, 2.0, 3.0, 7.0, money(100, 3), 0.5, 1.333, 12.0]),
            "conversion_factor": rng.choice([1.0, 12.0]),
            "price_list_rate": rng.choice([0.0, money(10000), money(100), 99.99, 3.335]),
            "rate": 0.0,
            "discount_percentage": 0.0,
            "discount_amount": 0.0,
            "margin_type": "",
            "margin_rate_or_amount": 0.0,
            "total_weight": maybe(0.2, lambda: money(100, 3)),
            "item_tax_template": None,
        }
        if rng.random() < 0.55:
            item["rate"] = rng.choice([money(10000), money(100), 0.1, 33.333, item["price_list_rate"]])
        if rng.random() < 0.2:
            item["discount_percentage"] = rng.choice([5.0, 10.0, 2.5, 100.0])
        elif rng.random() < 0.1:
            item["discount_amount"] = money(50)
        if rng.random() < 0.15:
            item["margin_type"] = rng.choice(["Percentage", "Amount"])
            item["margin_rate_or_amount"] = money(20)
        if rng.random() < 0.06:
            item["pricing_rules"] = "rule"
            item["_rule_margin"] = (rng.choice(["Percentage", "Amount", None]), money(20))
        if rng.random() < 0.03:
            item["qty"] = 0.0
        if doctype == "Quotation" and n and rng.random() < 0.25:
            item["is_alternative"] = 1
        items.append(item)

    taxes = []
    inclusive_bias = rng.choice([0.0, 0.0, 0.5, 1.0])
    for i in range(rng.choice([0, 1, 1, 2, 2, 3, 4])):
        charge = rng.choice(["On Net Total"] * 5 + ["Actual", "On Item Quantity"]
                            + (["On Previous Row Amount", "On Previous Row Total"] * 2 if i else []))
        tax = {
            "idx": i + 1,
            "charge_type": charge,
            "account_head": rng.choice(ACCOUNTS),
            "description": "x",
            "rate": rng.choice([11.0, 2.0, 10.0, 0.0, 7.5, 12.5, -2.0, 0.333]) if charge != "Actual" else 0.0,
            "tax_amount": sign * rng.choice([money(500), money(10), 100.0]) if charge == "Actual" else 0.0,
            "row_id": rng.randrange(1, i + 1) if charge.startswith("On Previous") else None,
            "included_in_print_rate": 0,
        }
        if charge != "Actual" and rng.random() < inclusive_bias:
            ref = tax["row_id"]
            ok = (ref is None
                  or (charge == "On Previous Row Amount" and taxes[ref - 1]["included_in_print_rate"])
                  or (charge == "On Previous Row Total" and all(t["included_in_print_rate"] for t in taxes[:ref])))
            tax["included_in_print_rate"] = int(ok)
        if buying:
            tax["category"] = rng.choice(["Total"] * 5 + ["Valuation and Total", "Valuation"])
            tax["add_deduct_tax"] = rng.choice(["Add"] * 4 + ["Deduct"])
            if tax["category"] == "Valuation":
                tax["included_in_print_rate"] = 0
                for t in taxes:
                    pass
        taxes.append(tax)
    # Baris inklusif yang mengacu baris eksklusif sudah dicegah; kategori Valuation tidak pernah inklusif.
    for tax in taxes:
        ref = tax["row_id"]
        if tax["included_in_print_rate"] and ref:
            rows = [taxes[ref - 1]] if tax["charge_type"] == "On Previous Row Amount" else taxes[:ref]
            if not all(t["included_in_print_rate"] for t in rows):
                tax["included_in_print_rate"] = 0

    if used_templates and taxes:
        for item in items:
            if rng.random() < 0.6:
                name = f"T{item['idx']}"
                rows = []
                for account in rng.sample(ACCOUNTS, rng.randrange(1, 3)):
                    na = rng.random() < 0.3
                    rows.append(Dict(tax_type=account, tax_rate=rng.choice([0.0, 5.0, 11.0]), not_applicable=int(na)))
                env.templates[name] = Dict(taxes=rows)
                item["item_tax_template"] = name

    advances, payments = [], []
    if invoice:
        doc["party_account_currency"] = rng.choice([doc["currency"], "IDR"])
        if rng.random() < 0.2:
            advances = [sign * money(20) for _ in range(rng.randrange(1, 3))]
        if rng.random() < 0.15:
            doc["write_off_amount"] = sign * money(5)
        elif rng.random() < 0.05:
            doc["write_off_outstanding_amount_automatically"] = 1
    if sales_invoice:
        if rng.random() < 0.2:
            doc["is_pos"] = 1
            payments = [{"amount": sign * rng.choice([money(1000), money(100000)]), "type": rng.choice(["Cash", "Bank"])}
                        for _ in range(rng.randrange(1, 3))]
            if is_return:
                doc["update_outstanding_for_self"] = 1
                doc["return_against"] = ""
                doc["is_return"] = 1
                doc["is_pos"] = 0
                payments = []
        if rng.random() < 0.05:
            doc["redeem_loyalty_points"] = 1
            doc["loyalty_amount"] = money(10)
    saving = rng.random() < 0.3
    return doctype, doc, items, taxes, advances, payments, saving


DOC_FIELDS = [
    "currency", "conversion_rate", "discount_amount", "base_discount_amount", "total_qty", "total", "base_total",
    "net_total", "base_net_total", "total_taxes_and_charges", "base_total_taxes_and_charges",
    "taxes_and_charges_added", "taxes_and_charges_deducted", "base_taxes_and_charges_added",
    "base_taxes_and_charges_deducted", "grand_total", "base_grand_total", "rounded_total", "base_rounded_total",
    "rounding_adjustment", "base_rounding_adjustment", "total_net_weight", "total_advance", "paid_amount",
    "base_paid_amount", "write_off_amount", "base_write_off_amount", "outstanding_amount", "change_amount",
    "base_change_amount",
]
ITEM_FIELDS = [
    "discount_percentage", "discount_amount", "margin_type", "margin_rate_or_amount", "rate_with_margin", "rate",
    "amount", "net_rate", "net_amount", "base_price_list_rate", "base_rate_with_margin", "base_rate",
    "base_net_rate", "base_amount", "base_net_amount", "distributed_discount_amount",
]
TAX_FIELDS = [
    "tax_amount", "tax_amount_after_discount_amount", "net_amount", "total", "base_tax_amount",
    "base_tax_amount_after_discount_amount", "base_net_amount", "base_total",
]


def precisions(doctype):
    out = []
    for table, fields in METAS[doctype].items():
        for name, df in fields.items():
            # Hanya presisi khusus; sisanya mengikuti bawaan Currency/Float di Rust, yang ikut teruji.
            if df.get("fieldtype") in NUMERIC and df.get("precision"):
                out.append([table, name, precision_of(doctype, table, name)])
    return out


def run():
    cases, errors = [], 0
    while len(cases) < COUNT:
        doctype, values, items, taxes, advances, payments, saving = scenario()
        doc = Doc(doctype, dict(values))
        doc.items = [Row(doctype, "items", dict(i)) for i in items]
        doc.taxes = [Row(doctype, "taxes", dict(t)) for t in taxes]
        doc.advances = [Row(doctype, "advances", {"allocated_amount": a}) for a in advances]
        doc.payments = [Row(doctype, "payments", dict(p)) for p in payments]
        if saving:
            doc._action = "save"
        frappe.flags.clear()

        item_tax = []
        for item in items:
            rate = {}
            if item["item_tax_template"]:
                for d in env.templates[item["item_tax_template"]].taxes:
                    rate[d.tax_type] = None if d.not_applicable else d.tax_rate
            item_tax.append(rate)
        rust_doc = {k: v for k, v in values.items() if k != "company" and v is not None}
        rust_doc["doctype"] = doctype
        rust_doc["items"] = []
        for item, rate in zip(items, item_tax):
            row = {k: v for k, v in item.items()
                   if k not in ("idx", "item_tax_template", "pricing_rules", "_rule_margin") and v is not None}
            row["item_tax_rate"] = rate
            if item.get("pricing_rules"):
                row["has_pricing_rules"] = True
                row["margin_type"] = item["_rule_margin"][0] or ""
                row["margin_rate_or_amount"] = item["_rule_margin"][1]
            rust_doc["items"].append(row)
        rust_doc["taxes"] = [{k: v for k, v in t.items() if k not in ("idx", "description") and v is not None} for t in taxes]
        rust_doc["advances"] = advances
        rust_doc["payments"] = payments
        for key in ("is_return", "disable_rounded_total", "is_cash_or_non_trade_discount", "is_pos",
                    "write_off_outstanding_amount_automatically", "update_outstanding_for_self",
                    "redeem_loyalty_points"):
            if key in rust_doc:
                rust_doc[key] = bool(rust_doc[key])
        for tax in rust_doc["taxes"]:
            tax["included_in_print_rate"] = bool(tax.get("included_in_print_rate"))
        for item in rust_doc["items"]:
            if "is_alternative" in item:
                item["is_alternative"] = bool(item["is_alternative"])

        case = {
            "doc": rust_doc,
            "settings": {
                "currency_precision": env.currency_precision,
                "rounding": env.rounding,
                "smallest": env.smallest,
                "round_row_wise_tax": bool(env.round_row_wise),
                "round_off": env.round_off,
                "previous_return_discount": env.previous_return_discount,
                "saving": saving,
                "precisions": precisions(doctype),
            },
        }
        try:
            calc = ns["calculate_taxes_and_totals"](doc)
            del calc
        except Thrown as e:
            errors += 1
            if errors > COUNT // 8:
                continue
            case["error"] = str(e)[:80]
            cases.append(case)
            continue
        except (ZeroDivisionError, TypeError):
            # Python sendiri gagal (mis. persen diskon 100 pada baris retur): bukan kasus yang bisa dibandingkan.
            continue

        def pick(row, fields):
            return {f: (row.get(f) if f in ("currency", "margin_type") else float(row.get(f) or 0)) for f in fields}

        expected = pick(doc, DOC_FIELDS)
        expected["items"] = [pick(i, ITEM_FIELDS) for i in doc.items]
        expected["taxes"] = [pick(t, TAX_FIELDS) for t in doc.taxes]
        index = {id(r): n for n, r in enumerate(doc.items)}
        tax_index = {id(r): n for n, r in enumerate(doc.taxes)}
        expected["item_wise"] = [
            [index[id(d["item"])], tax_index[id(d["tax"])], float(d["rate"] or 0), float(d["amount"]), float(d["taxable_amount"])]
            for d in (doc._item_wise_tax_details or [])
        ]
        case["expected"] = expected
        cases.append(case)
    with open(out_path, "w", encoding="utf-8") as f:
        f.write("[\n" + ",\n".join(json.dumps(c, separators=(",", ":")) for c in cases) + "\n]\n")
    print(f"{len(cases)} kasus, {sum('error' in c for c in cases)} berupa error")


run()
