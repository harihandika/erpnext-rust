"""Golden test peta GL Sales Invoice terhadap `SalesInvoiceGLComposer` ERPNext asli (piutang, pajak, pendapatan per
item, pembulatan; termasuk multi mata uang).

Pemakaian: python tools/golden/sales_invoice_gl.py <folder frappe/frappe> <folder erpnext/erpnext> <keluaran> [jumlah] [seed]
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

CURRENCIES = {"Piutang IDR": "IDR", "Piutang USD": "USD", "Jual IDR": "IDR", "Jual USD": "USD", "PPN IDR": "IDR",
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


def methods(path, class_name, names):
    with open(path, encoding="utf-8") as f:
        tree = ast.parse(f.read())
    cls = next(n for n in tree.body if isinstance(n, ast.ClassDef) and n.name == class_name)
    wanted = [n for n in cls.body if isinstance(n, ast.FunctionDef) and n.name in names]
    assert {n.name for n in wanted} == set(names), (class_name, names)
    for n in wanted:
        n.decorator_list = []
    module = ast.Module(body=[ast.ImportFrom("__future__", [ast.alias("annotations")], 0), *wanted], type_ignores=[])
    scope = dict(ns)
    exec(compile(ast.fix_missing_locations(module), path, "exec"), scope)
    return {n: scope[n] for n in names}


composer_path = os.path.join(erpnext_dir, "accounts", "doctype", "sales_invoice", "services", "gl_composer.py")
functions = methods(composer_path, "SalesInvoiceGLComposer",
                    ["make_customer_gl_entry", "make_tax_gl_entries", "_append_item_income_gl_entry",
                     "make_gle_for_rounding_adjustment", "_get_amount_in_account_currency", "_resolve_against_voucher"])


class TaxService:
    def __init__(self, doc):
        pass

    def get_tax_amounts(self, tax, enable):
        return tax.tax_amount_after_discount_amount, tax.base_tax_amount_after_discount_amount

    def get_amount_and_base_amount(self, item, enable):
        return item.net_amount, item.base_net_amount


for f in functions.values():
    f.__globals__["TaxService"] = TaxService


class Row(Dict):
    def precision(self, field):
        return 2


class Doc(Row):
    def is_internal_transfer(self):
        return False


class Composer:
    def __init__(self, doc):
        self.doc = doc

    def get_item_income_account(self, item):
        return item.income_account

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
    for _ in range(rng.randrange(1, 4)):
        net = rng.choice([0.0, money(), money(), money(1, 1000)])
        items.append(Row(net_amount=net, base_net_amount=base(net), income_account=own("Jual"), cost_center="Pusat"))
    taxes = []
    for _ in range(rng.randrange(0, 3)):
        amount = rng.choice([0.0, money(), -money(1, 100000)])
        taxes.append(Row(tax_amount_after_discount_amount=amount, base_tax_amount_after_discount_amount=base(amount),
                         account_head=own("PPN"), cost_center="Pusat"))
    grand = ns["flt"](sum(i.net_amount for i in items) + sum(t.tax_amount_after_discount_amount for t in taxes), 2)
    rounded_total = rng.choice([0.0, float(round(grand))])
    adjustment = ns["flt"](rounded_total - grand, 2) if rounded_total else 0.0
    doc = Doc(company="_C", company_currency="IDR", currency=currency, conversion_rate=rate, customer="Budi",
              name="SI-1", cost_center="Pusat", debit_to="Piutang " + party, party_account_currency=party,
              against_income_account="Jual", grand_total=grand, base_grand_total=base(grand),
              rounded_total=rounded_total, base_rounded_total=base(rounded_total), rounding_adjustment=adjustment,
              base_rounding_adjustment=base(adjustment), taxes=taxes, items=items, due_date=None,
              use_company_roundoff_cost_center=0, is_opening="No", is_return=0)
    composer = Composer(doc)
    gl = []
    composer.make_customer_gl_entry(gl)
    composer.make_tax_gl_entries(gl)
    for item in items:
        if ns["flt"](item.base_net_amount, 2):
            composer._append_item_income_gl_entry(item, gl, TaxService(doc), 0)
    composer.make_gle_for_rounding_adjustment(gl)
    for e in gl:
        # `set_transaction_currency_and_rate_in_gl_map`
        e.transaction_currency, e.transaction_exchange_rate = currency, rate
    number = lambda v: repr(float(v or 0))
    cases.append({
        "doc": {k: (number(v) if isinstance(v, float) else v) for k, v in doc.items() if k not in ("items", "taxes")},
        "items": [{"net_amount": number(i.net_amount), "base_net_amount": number(i.base_net_amount),
                   "income_account": i.income_account} for i in items],
        "taxes": [{"amount": number(t.tax_amount_after_discount_amount),
                   "base": number(t.base_tax_amount_after_discount_amount), "account": t.account_head} for t in taxes],
        "lines": [[e.account, e.account_currency, e.get("against_voucher") or ""] + [number(e.get(f)) for f in FIELDS]
                  for e in gl],
    })

with open(out, "w", encoding="utf-8") as f:
    f.write("[\n" + ",\n".join(json.dumps(c, separators=(",", ":")) for c in cases) + "\n]\n")
print(len(cases), sum(len(c["lines"]) for c in cases))
