"""Golden test peta GL Purchase Invoice (tanpa stok) terhadap `PurchaseInvoiceGLComposer` ERPNext asli (utang, beban per
item, pajak tambah/potong, pembulatan; termasuk multi mata uang).

Pemakaian: python tools/golden/purchase_invoice_gl.py <folder frappe/frappe> <folder erpnext/erpnext> <keluaran> [jumlah] [seed]
"""

import ast
import json
import math
import os
import random
import sys
from decimal import MAX_PREC, ROUND_HALF_UP, Decimal, localcontext

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from frappe_stub import Dict, load_functions  # noqa: E402

frappe_dir, erpnext_dir, out = sys.argv[1], sys.argv[2], sys.argv[3]
count = int(sys.argv[4]) if len(sys.argv) > 4 else 300
rng = random.Random(int(sys.argv[5]) if len(sys.argv) > 5 else 9)

CURRENCIES = {"Hutang IDR": "IDR", "Hutang USD": "USD", "Beban IDR": "IDR", "Beban USD": "USD", "PPN IDR": "IDR",
              "PPN USD": "USD", "Bulat": "IDR"}

ns = {"math": math, "Decimal": Decimal, "MAX_PREC": MAX_PREC, "ROUND_HALF_UP": ROUND_HALF_UP,
      "localcontext": localcontext}
frappe = Dict(get_system_settings=lambda key: None, get_single_value=lambda *a: 0, throw=None, _dict=Dict)
ns["frappe"] = frappe
load_functions(os.path.join(frappe_dir, "utils", "data.py"),
               ["flt", "cint", "rounded", "_bankers_rounding_legacy", "_round_away_from_zero", "_bankers_rounding"], ns)
ns.update(_=lambda s: s, get_account_currency=lambda account: CURRENCIES[account],
          get_round_off_account_and_cost_center=lambda *a, **k: ("Bulat", "Pusat", None),
          get_link_to_form=lambda *a: a[-1])
load_functions(os.path.join(erpnext_dir, "accounts", "services", "taxes.py"), ["set_balance_in_account_currency"], ns)


class StripImports(ast.NodeTransformer):
    """Impor di dalam method digantikan nama yang disediakan test ini."""

    def visit_ImportFrom(self, node):
        return None


def methods(path, class_name, names):
    with open(path, encoding="utf-8") as f:
        tree = ast.parse(f.read())
    cls = next(n for n in tree.body if isinstance(n, ast.ClassDef) and n.name == class_name)
    wanted = [StripImports().visit(n) for n in cls.body if isinstance(n, ast.FunctionDef) and n.name in names]
    assert {n.name for n in wanted} == set(names), (class_name, names)
    for n in wanted:
        n.decorator_list = []
    module = ast.Module(body=[ast.ImportFrom("__future__", [ast.alias("annotations")], 0), *wanted], type_ignores=[])
    scope = dict(ns)
    exec(compile(ast.fix_missing_locations(module), path, "exec"), scope)
    return {n: scope[n] for n in names}


composer_path = os.path.join(erpnext_dir, "accounts", "doctype", "purchase_invoice", "services", "gl_composer.py")
functions = methods(composer_path, "PurchaseInvoiceGLComposer",
                    ["make_supplier_gl_entry", "add_supplier_gl_entry", "make_item_gl_entries",
                     "make_tax_gl_entries", "make_gle_for_rounding_adjustment"])


class TaxService:
    def __init__(self, doc):
        pass

    def get_tax_amounts(self, tax, enable):
        return tax.tax_amount_after_discount_amount, tax.base_tax_amount_after_discount_amount

    def get_amount_and_base_amount(self, item, enable):
        return item.net_amount, item.base_net_amount


frappe.get_all = lambda *a, **k: []
frappe.get_cached_value = lambda *a, **k: 0
frappe.db = Dict(get_single_value=lambda *a: 0)
for f in functions.values():
    f.__globals__.update(TaxService=TaxService, get_receipts_with_gl_entries=lambda *a: set(),
                         get_purchase_document_details=lambda doc: ({}, {}),
                         get_custom_dimension_overrides=lambda entry: {})


class Row(Dict):
    def precision(self, field):
        return 2


class Doc(Row):
    def is_internal_transfer(self):
        return False

    def get_stock_items(self):
        return []

    def get_item_account_wise_lcv_entries(self):
        return {}

    def get_capitalized_valuation_tax(self):
        return {}


class Composer:
    def __init__(self, doc):
        self.doc = doc

    def get_gl_dict(self, args, account_currency=None, item=None):
        entry = Dict(debit=0, credit=0, debit_in_account_currency=0, credit_in_account_currency=0)
        entry.update(args)
        ns["set_balance_in_account_currency"](entry, account_currency or CURRENCIES[entry.account],
                                              self.doc.conversion_rate, "IDR")
        return entry


for name, f in functions.items():
    setattr(Composer, name, f)


def money(low=1, high=10**9):
    return rng.randrange(low, high) / 100


FIELDS = ["debit", "credit", "debit_in_account_currency", "credit_in_account_currency",
          "debit_in_transaction_currency", "credit_in_transaction_currency"]
cases = []
for _ in range(count):
    currency = rng.choice(["IDR", "USD"])
    rate = 1.0 if currency == "IDR" else rng.choice([15750.0, 16123.45, 0.5, round(rng.uniform(1, 20000), 6)])
    party = "IDR" if currency == "IDR" else rng.choice(["IDR", "USD"])

    def base(v):
        return ns["flt"](v * rate, 2)

    def own(prefix):
        return prefix + " " + (rng.choice(["IDR", currency]))

    items = []
    for i in range(rng.randrange(1, 4)):
        net = rng.choice([0.0, money(), money(), money(1, 1000)])
        items.append(Row(name=str(i), item_code="", net_amount=net, base_net_amount=base(net),
                         expense_account=own("Beban"), cost_center="Pusat"))
    taxes = []
    for i in range(rng.randrange(0, 3)):
        amount = rng.choice([0.0, money(), money(1, 100000)])
        taxes.append(Row(name=str(i), tax_amount_after_discount_amount=amount,
                         base_tax_amount_after_discount_amount=base(amount), account_head=own("PPN"),
                         cost_center="Pusat", category="Total", add_deduct_tax=rng.choice(["Add", "Deduct"])))
    signed = [t.tax_amount_after_discount_amount * (1 if t.add_deduct_tax == "Add" else -1) for t in taxes]
    grand = ns["flt"](sum(i.net_amount for i in items) + sum(signed), 2)
    rounded_total = rng.choice([0.0, float(round(grand))])
    adjustment = ns["flt"](rounded_total - grand, 2) if rounded_total else 0.0
    doc = Doc(company="_C", company_currency="IDR", currency=currency, conversion_rate=rate, supplier="PT",
              name="PI-1", doctype="Purchase Invoice", cost_center="Pusat", credit_to="Hutang " + party,
              party_account_currency=party, against_expense_account="Beban", grand_total=grand,
              base_grand_total=base(grand), rounded_total=rounded_total, base_rounded_total=base(rounded_total),
              rounding_adjustment=adjustment, base_rounding_adjustment=base(adjustment), taxes=taxes, items=items,
              due_date=None, use_company_roundoff_cost_center=0, is_opening="No", is_return=0, update_stock=0,
              auto_accounting_for_stock=0, negative_expense_to_be_booked=0.0)
    composer = Composer(doc)
    gl = []
    composer.make_supplier_gl_entry(gl)
    composer.make_item_gl_entries(gl)
    composer.make_tax_gl_entries(gl)
    composer.make_gle_for_rounding_adjustment(gl)
    number = lambda v: repr(float(v or 0))
    cases.append({
        "doc": {k: (number(v) if isinstance(v, float) else v) for k, v in doc.items() if k not in ("items", "taxes")},
        "items": [{"net_amount": number(i.net_amount), "base_net_amount": number(i.base_net_amount),
                   "account": i.expense_account} for i in items],
        "taxes": [{"amount": number(t.tax_amount_after_discount_amount),
                   "base": number(t.base_tax_amount_after_discount_amount), "account": t.account_head,
                   "add_deduct": t.add_deduct_tax} for t in taxes],
        "lines": [[e.account, e.account_currency, e.get("against_voucher") or ""] + [number(e.get(f)) for f in FIELDS]
                  for e in gl],
    })

with open(out, "w", encoding="utf-8") as f:
    f.write("[\n" + ",\n".join(json.dumps(c, separators=(",", ":")) for c in cases) + "\n]\n")
print(len(cases), sum(len(c["lines"]) for c in cases))
