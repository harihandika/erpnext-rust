"""Golden test `erp_transactions::buying_controller::update_valuation_rate`: dokumen pembelian acak (Purchase
Receipt / Purchase Invoice) dijalankan oleh method asli `BuyingController` (`update_valuation_rate`,
`get_tax_details`, `get_item_tax_amount`, `distribute_actual_tax_amount`, `_spread_charge_over_items`,
`get_chargeable_qty`, `get_valued_stock_qty`, `get_asset_items`, `get_item_wise_tax_amounts`) dan fungsi modul
(`is_valued_by_item_wise_tax`, `get_stock_qty`, `bills_rejected_quantity`, `is_rejected_material_valued`), lalu
hasilnya dibandingkan dengan Rust.

Method diambil dari kelas `BuyingController` lewat AST dan dipasang ke kelas dokumen tiruan. Yang ditiru: master
Item (stok/non-stok), presisi field baris, `round_floats_in`, Buying Settings, dan `get_conversion_factor` (1).

Pemakaian:
    python -I -B tools/golden/buying_valuation.py <frappe/frappe> <erpnext/erpnext> <file_keluaran.json> [jumlah] [seed]
"""

import ast
import json
import math
import os
import random
import sys
from decimal import ROUND_HALF_UP, Decimal

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from frappe_stub import Dict, load_functions  # noqa: E402

frappe_dir, erpnext_dir, out_path = sys.argv[1:4]
COUNT = int(sys.argv[4]) if len(sys.argv) > 4 else 500
SEED = int(sys.argv[5]) if len(sys.argv) > 5 else 2026

STOCK_ITEMS = {"S1", "S2"}
# field angka baris `<doctype> Item` (fieldtype sama dengan DocType uji di Rust)
CURRENCY_FIELDS = ["base_net_amount", "base_net_rate", "landed_cost_voucher_amount", "item_tax_amount",
                   "amount_difference_with_purchase_invoice", "valuation_rate"]
FLOAT_FIELDS = ["qty", "rejected_qty", "stock_qty", "conversion_factor"]

env = Dict(currency_precision=2, rounding="Banker's Rounding (legacy)", settings={})


def precision_of(field):
    return env.currency_precision if field in CURRENCY_FIELDS else 3


class Row(Dict):
    def precision(self, field, parentfield=None):
        return precision_of(field)


def get_single_value(doctype, field):
    return env.settings.get(field, 0)


frappe = Dict(
    _dict=Dict,
    get_single_value=get_single_value,
    db=Dict(get_single_value=get_single_value),
    get_cached_value=lambda *a, **k: None,
    get_system_settings=lambda key: env.rounding if key == "rounding_method" else None,
)
ns = {"frappe": frappe, "math": math, "Decimal": Decimal, "ROUND_HALF_UP": ROUND_HALF_UP, "json": json}
load_functions(
    os.path.join(frappe_dir, "utils", "data.py"),
    ["flt", "cint", "cstr", "rounded", "_bankers_rounding_legacy", "_round_away_from_zero", "_bankers_rounding"],
    ns,
)
ns.update(
    NOT_APPLICABLE_TAX="N/A",
    get_conversion_factor=lambda item_code, uom: {"conversion_factor": 1.0},
    get_transit_amount=lambda item, qty: None,
)
controller = os.path.join(erpnext_dir, "controllers", "buying_controller.py")
load_functions(
    controller,
    ["PREVIOUS_ROW_CHARGE_TYPES", "is_valued_by_item_wise_tax", "get_stock_qty", "update_regional_item_valuation_rate"],
    ns,
)
load_functions(
    os.path.join(erpnext_dir, "buying", "doctype", "buying_settings", "buying_settings.py"),
    ["is_rejected_material_valued", "is_material_from_in_transit_warehouse", "bills_rejected_quantity"],
    ns,
)

METHODS = ["update_valuation_rate", "get_tax_details", "get_item_tax_amount", "distribute_actual_tax_amount",
           "get_item_wise_tax_amounts", "_spread_charge_over_items", "get_chargeable_qty", "get_valued_stock_qty",
           "get_asset_items"]
with open(controller, encoding="utf-8") as f:
    tree = ast.parse(f.read(), filename=controller)
cls = next(n for n in tree.body if isinstance(n, ast.ClassDef) and n.name == "BuyingController")
methods = [n for n in cls.body if isinstance(n, ast.FunctionDef) and n.name in METHODS]
missing = set(METHODS) - {m.name for m in methods}
if missing:
    raise SystemExit(f"tidak ditemukan di BuyingController: {sorted(missing)}")
for m in methods:
    m.decorator_list = []
module = ast.Module(
    body=[ast.ImportFrom("__future__", [ast.alias("annotations")], 0),
          ast.ClassDef("Methods", [], [], methods, [], type_params=[])],
    type_ignores=[],
)
exec(compile(ast.fix_missing_locations(module), controller, "exec"), ns)


class Doc(Row, ns["Methods"]):
    @property
    def items(self):  # `dict.items` menutupi atribut tabel `items`
        return self["items"]

    def get_stock_items(self):
        return [c for c in {d.item_code for d in self.items} if c in STOCK_ITEMS]

    def is_internal_transfer(self):
        return False

    def round_floats_in(self, doc, fieldnames=None, do_not_round_fields=None):
        for field in CURRENCY_FIELDS + FLOAT_FIELDS:
            if do_not_round_fields and field in do_not_round_fields:
                continue
            doc[field] = ns["flt"](doc.get(field), precision_of(field))


def money(rng, high=1000):
    return round(rng.uniform(0, high), rng.choice([2, 2, 3, 4]))


def make_case(rng):
    doctype = rng.choice(["Purchase Receipt"] * 3 + ["Purchase Invoice"])
    items = []
    for i in range(1, rng.randint(1, 5) + 1):
        code = rng.choice(["S1", "S1", "S2", "N1", "A1", ""])
        qty = rng.choice([0, 1, 2, 2.5, 3, 10, round(rng.uniform(0.1, 20), 3)])
        rate = money(rng, 500)
        accounts = rng.sample(["V1", "V2", "T1"], rng.randint(0, 3))
        tax_rate = {a: rng.choice([5, 10, 11.5, 0, "N/A"]) for a in accounts}
        row = {
            "idx": i,
            "name": f"r{i}",
            "item_code": code,
            "uom": "Nos",
            "is_fixed_asset": 1 if code == "A1" else 0,
            "qty": qty,
            "rejected_qty": rng.choice([0, 0, 0, 1, 2.5]),
            "conversion_factor": rng.choice([1, 1, 2.5, 12, 0, 0.333]),
            "base_net_rate": rate,
            "base_net_amount": rng.choice([round(qty * rate, 2), money(rng), 0]),
            "item_tax_rate": json.dumps(tax_rate) if accounts or rng.random() < 0.5 else "",
        }
        if rng.random() < 0.3:
            row["landed_cost_voucher_amount"] = money(rng, 100)
        if rng.random() < 0.15:
            row["amount_difference_with_purchase_invoice"] = money(rng, 50)
        items.append(row)
    taxes = []
    for i in range(1, rng.randint(0, 4) + 1):
        charge_type = rng.choice(["On Net Total", "On Net Total", "Actual", "Actual", "On Previous Row Amount",
                                  "On Previous Row Total", "On Item Quantity"])
        taxes.append({
            "idx": i,
            "name": f"t{i}",
            "category": rng.choice(["Valuation", "Valuation and Total", "Valuation and Total", "Total"]),
            "charge_type": charge_type,
            "account_head": rng.choice(["V1", "V2", "T1"]),
            "add_deduct_tax": rng.choice(["Add", "Add", "Deduct"]),
            "base_tax_amount_after_discount_amount": rng.choice([money(rng, 300), money(rng, 300), 0]),
            "allocate_full_amount_to_stock_items": rng.choice([0, 1]) if charge_type == "Actual" else 0,
            "allocate_by_item_wise_tax": rng.choice([0, 1]),
        })
    details = [
        {"item_row": item["name"], "tax_row": tax["name"], "amount": money(rng, 80)}
        for tax in taxes if tax["charge_type"] in ("On Item Quantity", "On Previous Row Amount", "On Previous Row Total")
        for item in items if rng.random() < 0.8
    ]
    return {
        "doctype": doctype,
        "precision": rng.choice([2, 2, 3]),
        "rounding": rng.choice(["Banker's Rounding (legacy)", "Banker's Rounding", "Commercial Rounding"]),
        "settings": {
            "set_valuation_rate_for_rejected_materials": rng.choice([0, 1]),
            "bill_for_rejected_quantity_in_purchase_invoice": rng.choice([0, 1]),
        },
        "doc": {"company": "_C", "update_stock": rng.choice([0, 1]), "items": items, "taxes": taxes,
                "item_wise_tax_details": details},
    }


def run(case):
    env.currency_precision = case["precision"]
    env.rounding = case["rounding"]
    env.settings = case["settings"]
    values = case["doc"]
    doc = Doc(values)
    doc.doctype = case["doctype"]
    doc.items = [Row(r) for r in values["items"]]
    doc.taxes = [Row(t) for t in values["taxes"]]
    doc.item_wise_tax_details = [Row(r) for r in values["item_wise_tax_details"]]
    doc.update_valuation_rate()
    return [
        {k: r.get(k) for k in ("idx", "item_tax_amount", "valuation_rate", "conversion_factor", "base_net_amount")}
        for r in doc.items
    ]


def main():
    rng = random.Random(SEED)
    cases, errors = [], 0
    while len(cases) < COUNT:
        case = make_case(rng)
        try:
            case["result"] = run(json.loads(json.dumps(case)))
        except ZeroDivisionError:
            errors += 1
            continue
        cases.append(case)
    with open(out_path, "w", encoding="utf-8", newline="\n") as f:
        json.dump({"seed": SEED, "cases": cases}, f, indent=None, separators=(",", ":"), sort_keys=True)
        f.write("\n")
    print(f"{len(cases)} kasus ditulis ke {out_path} ({errors} kasus pembagian nol dilewati)")


main()
