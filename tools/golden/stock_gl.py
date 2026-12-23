"""Golden test `erp_transactions::stock_gl`: voucher stok acak dijalankan oleh fungsi asli
`base_stock_gl_composer.py` (beserta `get_gl_dict`, peta akun gudang, dan peta akun per item), lalu peta GL mentahnya
(sebelum `process_gl_map`, yang sudah diuji golden `general_ledger`) dibandingkan dengan Rust.

Yang ditiru: akses master (Company, Account, Warehouse, Item, Item Group, Brand), Stock Ledger Entry, tahun buku.
Accounting Dimension, override regional, dan hook tidak dipakai.

Pemakaian:
    python -I -B tools/golden/stock_gl.py <frappe/frappe> <erpnext/erpnext> <keluaran.json> [dunia] [seed]
"""

import ast
import contextlib
import json
import math
import os
import random
import sys
import types
from decimal import ROUND_HALF_UP, Decimal

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from frappe_stub import Dict, load_functions  # noqa: E402

frappe_dir, erpnext_dir, out_path = sys.argv[1:4]
WORLDS = int(sys.argv[4]) if len(sys.argv) > 4 else 150
SEED = int(sys.argv[5]) if len(sys.argv) > 5 else 2026
COMPANY = "_C"

STOCK_ACCOUNTS = {"Stock A": "IDR", "Stock B": "IDR", "Stock USD": "USD"}
# {nama: (mata uang, report_type)}
OTHER_ACCOUNTS = {"COGS": ("IDR", "Profit and Loss"), "Expense": ("IDR", "Profit and Loss"),
                  "Expense USD": ("USD", "Profit and Loss"), "Suspense": ("IDR", "Balance Sheet"),
                  "Added": ("IDR", "Profit and Loss"), "Contra": ("IDR", "Profit and Loss")}
# {nama: (lft, rgt, is_group, induk, company)}
WAREHOUSES = {"All": (1, 10, 1, None, COMPANY), "Zone": (2, 7, 1, "All", COMPANY), "W1": (3, 4, 0, "Zone", COMPANY),
              "W2": (5, 6, 0, "Zone", COMPANY), "W3": (8, 9, 0, "All", COMPANY), "Loose": (11, 12, 0, None, None)}
LEAVES = ["W1", "W2", "W3"]
# {item: (group, brand, is_stock_item)}
ITEMS = {"I1": ("G1", "B1", 1), "I2": ("G2", None, 1), "I3": ("G1", None, 0)}
DEFAULT_FIELDS = ["default_inventory_account", "inventory_account_currency", "expenses_added_to_stock_account",
                  "expenses_added_to_stock_contra_account"]
ENTRY_FIELDS = ["company", "posting_date", "fiscal_year", "voucher_type", "voucher_no", "voucher_subtype", "account",
                "against", "cost_center", "project", "remarks", "is_opening", "account_currency",
                "transaction_currency"]
AMOUNT_FIELDS = ["debit", "credit", "debit_in_account_currency", "credit_in_account_currency",
                 "transaction_exchange_rate", "debit_in_transaction_currency", "credit_in_transaction_currency"]


class Thrown(Exception):
    pass


def throw(message, *a, **k):
    raise Thrown(str(message))


world = Dict()
frappe = Dict(throw=throw, _dict=Dict, flags=Dict(), in_test=True, get_hooks=lambda *a, **k: [])


def account_row(name):
    if name in STOCK_ACCOUNTS:
        return Dict(account_currency=STOCK_ACCOUNTS[name], report_type="Balance Sheet")
    currency, report_type = OTHER_ACCOUNTS[name]
    return Dict(account_currency=currency, report_type=report_type)


def get_cached_value(doctype, name, field):
    if not name:
        return None
    if doctype == "Company":
        return world.company.get(field)
    if doctype == "Account":
        return account_row(name).get(field)
    if doctype == "Warehouse":
        return warehouse_doc(name).get(field)
    if doctype == "Item":
        return ITEMS[name][2]
    raise KeyError(doctype)


def warehouse_doc(name):
    lft, rgt, is_group, parent, company = WAREHOUSES[name]
    return Dict(name=name, lft=lft, rgt=rgt, is_group=is_group, parent_warehouse=parent, company=company,
                account=world.warehouses.get(name))


def get_cached_doc(doctype, name):
    assert doctype == "Warehouse"
    return warehouse_doc(name)


def get_all(doctype, filters=None, fields=None, pluck=None, order_by=None, limit=None):
    if doctype == "Account":
        assert filters == {"account_type": "Stock", "is_group": 0, "company": COMPANY}
        return sorted(world.stock_accounts)
    assert doctype == "Warehouse"
    rows = sorted((warehouse_doc(n) for n in WAREHOUSES), key=lambda w: (w.lft, w.rgt))
    if pluck:
        found = [w for w in rows if w.lft <= filters["lft"][1] and w.rgt >= filters["rgt"][1]
                 and w.company == filters["company"] and w.account]
        return [w.account for w in sorted(found, key=lambda w: -w.lft)][:limit]
    return [w for w in rows if not filters or w.company == filters["company"]]


def get_default_row(source, name):
    return Dict(world.defaults.get(source, {}).get(name) or {})


def get_item_defaults(item_code, company):
    group, brand, is_stock = ITEMS[item_code]
    out = Dict(name=item_code, item_group=group, brand=brand, is_stock_item=is_stock)
    out.update(get_default_row("item", item_code))
    return out


def get_item_group_defaults(item_code, company):
    return get_default_row("group", ITEMS[item_code][0])


def get_brand_defaults(item_code, company):
    return get_default_row("brand", ITEMS[item_code][1])


for module_name, function in [("erpnext.setup.doctype.brand.brand", get_brand_defaults),
                              ("erpnext.setup.doctype.item_group.item_group", get_item_group_defaults),
                              ("erpnext.stock.doctype.item.item", get_item_defaults)]:
    parts = module_name.split(".")
    for i in range(1, len(parts) + 1):
        sys.modules.setdefault(".".join(parts[:i]), types.ModuleType(".".join(parts[:i])))
    setattr(sys.modules[module_name], function.__name__, function)

PURPOSES = {"COST_OF_GOODS_SOLD": "default_expense_account", "INVENTORY": "default_inventory_account",
            "EXPENSES_ADDED_TO_STOCK": "expenses_added_to_stock_account",
            "EXPENSES_ADDED_TO_STOCK_CONTRA": "expenses_added_to_stock_contra_account"}

frappe.update(
    get_cached_value=get_cached_value,
    get_cached_doc=get_cached_doc,
    get_all=get_all,
    get_precision=lambda doctype, field: 2,
    get_system_settings=lambda key: "Banker's Rounding (legacy)" if key == "rounding_method" else None,
    bold=lambda x: f"<strong>{x}</strong>",
    unscrub=lambda x: x.replace("_", " ").title(),
    db=Dict(get_value=lambda doctype, name, field, **k: get_cached_value(doctype, name, field),
            get_single_value=lambda doctype, field: world.book_stock_expense),
)

ns = {
    "frappe": frappe, "math": math, "Decimal": Decimal, "ROUND_HALF_UP": ROUND_HALF_UP, "_": lambda msg: msg,
    "bold": frappe.bold, "formatdate": str, "temporary_flag": lambda *a: contextlib.nullcontext(),
    "get_fiscal_years": lambda date, company=None: [["2026"]], "get_accounting_dimensions": lambda: [],
    "update_gl_dict_with_regional_fields": lambda doc, gl_dict: None,
    "update_gl_dict_with_app_based_fields": lambda doc, gl_dict: None,
    "get_account_currency": lambda account: get_cached_value("Account", account, "account_currency"),
    "get_default_account": lambda company, purpose: world.company.get(PURPOSES[purpose]),
    "process_gl_map": lambda gl_list, **k: gl_list,
    "get_item_defaults": get_item_defaults, "get_item_group_defaults": get_item_group_defaults,
    "get_brand_defaults": get_brand_defaults, **{name: name for name in PURPOSES},
}
load_functions(os.path.join(frappe_dir, "utils", "data.py"),
               ["flt", "cint", "cstr", "rounded", "_bankers_rounding_legacy", "_round_away_from_zero",
                "_bankers_rounding"], ns)
load_functions(os.path.join(erpnext_dir, "accounts", "services", "taxes.py"), ["set_balance_in_account_currency"], ns)
load_functions(os.path.join(erpnext_dir, "accounts", "services", "base_gl_composer.py"),
               ["get_gl_dict", "get_voucher_subtype", "get_value_in_transaction_currency", "validate_account_currency",
                "BaseGLComposer"], ns)
load_functions(os.path.join(erpnext_dir, "stock", "__init__.py"),
               ["get_warehouse_account_map", "get_warehouse_account", "get_company_default_inventory_account",
                "get_company_stock_accounts"], ns)
load_functions(os.path.join(erpnext_dir, "stock", "services", "base_stock_gl_composer.py"),
               ["BaseStockGLComposer", "get_expenses_added_to_stock_accounts"], ns)
load_functions(os.path.join(erpnext_dir, "accounts", "services", "internal_transfer.py"),
               ["InternalTransferService"], ns)
CONTROLLER = os.path.join(erpnext_dir, "controllers", "stock_controller.py")
load_functions(CONTROLLER, ["get_item_wise_inventory_account_map"], ns)


def load_methods(path, class_name, names):
    """Method `names` dari kelas `class_name` sebagai kelas baru."""
    with open(path, encoding="utf-8") as f:
        tree = ast.parse(f.read(), filename=path)
    cls = next(n for n in tree.body if isinstance(n, ast.ClassDef) and n.name == class_name)
    methods = [n for n in cls.body if isinstance(n, ast.FunctionDef) and n.name in names]
    assert {m.name for m in methods} == set(names), names
    module = ast.Module(body=[ast.ImportFrom("__future__", [ast.alias("annotations")], 0),
                              ast.ClassDef("Methods", [], [], methods, [])], type_ignores=[])
    scope = dict(ns)
    exec(compile(ast.fix_missing_locations(module), path, "exec"), ns, scope)
    return scope["Methods"]


Methods = load_methods(CONTROLLER, "StockController",
                       ["get_inventory_account_dict", "get_inventory_account_map",
                        "get_item_wise_inventory_account_map", "use_item_inventory_account"])


class Doc(Methods):
    def __init__(self, data, sles):
        self.data = data
        self.sles = sles

    def __getattr__(self, name):
        return self.data.get(name)

    def get(self, key, default=None):
        return self.data.get(key, default)

    @property
    def company_currency(self):
        return world.company["default_currency"]

    def is_internal_transfer(self):
        return ns["InternalTransferService"](self).is_internal_transfer()

    def get_stock_ledger_details(self):
        out = {}
        for sle in self.sles:
            out.setdefault(sle.voucher_detail_no, []).append(sle)
        return out


def pick(rng, chance, values):
    return rng.choice(values) if rng.random() < chance else None


def make_defaults(rng, inventory_chance, added_chance):
    row = {}
    account = pick(rng, inventory_chance, list(world.stock_accounts))
    if account:
        row["default_inventory_account"] = account
        if rng.random() < 0.7:
            row["inventory_account_currency"] = STOCK_ACCOUNTS[account]
    for field, account in [("expenses_added_to_stock_account", "Added"),
                           ("expenses_added_to_stock_contra_account", "Contra")]:
        if rng.random() < added_chance:
            row[field] = account
    return row


def make_world(rng):
    world.clear()
    world.stock_accounts = sorted(rng.choice([["Stock A"], ["Stock B"], ["Stock A", "Stock B"],
                                              ["Stock A", "Stock B"], ["Stock A", "Stock B", "Stock USD"]]))
    item_wise = int(rng.random() < 0.25)
    world.company = {
        "default_currency": "IDR",
        "enable_item_wise_inventory_account": item_wise,
        "default_inventory_account": pick(rng, 0.7, world.stock_accounts),
        "default_expense_account": pick(rng, 0.9, ["COGS"]),
        "expenses_added_to_stock_account": pick(rng, 0.8, ["Added"]),
        "expenses_added_to_stock_contra_account": pick(rng, 0.8, ["Contra"]),
        "cost_center": pick(rng, 0.8, ["Main"]),
    }
    world.warehouses = {name: pick(rng, 0.5, world.stock_accounts) for name in WAREHOUSES}
    world.defaults = {
        "item": {i: make_defaults(rng, 0.6, 0.25) for i in ITEMS},
        "group": {g: make_defaults(rng, 0.7, 0.3) for g in ("G1", "G2")},
        "brand": {"B1": make_defaults(rng, 0.5, 0.4)},
    }
    world.book_stock_expense = int(rng.random() < 0.7)


def make_case(rng):
    doctype = rng.choice(["Delivery Note", "Stock Entry", "Purchase Receipt", "Sales Invoice", "Purchase Invoice"])
    currency = "USD" if rng.random() < 0.25 else "IDR"
    internal = rng.random() < 0.3
    doc = {
        "doctype": doctype, "name": "V-1", "company": COMPANY, "posting_date": "2026-05-10", "currency": currency,
        "conversion_rate": 1 if currency == "IDR" else rng.choice([15000, 16250.5, 3]),
        "remarks": pick(rng, 0.3, ["Catatan"]), "is_opening": pick(rng, 0.15, ["Yes", "No"]),
        "project": pick(rng, 0.3, ["P-DOC"]), "is_return": int(rng.random() < 0.2),
        "is_debit_note": int(rng.random() < 0.2), "stock_entry_type": "Material Issue",
        "is_internal_customer": int(internal and doctype in ("Delivery Note", "Sales Invoice")),
        "is_internal_supplier": int(internal and doctype in ("Purchase Receipt", "Purchase Invoice")),
        "represents_company": COMPANY if internal and rng.random() < 0.8 else None,
    }
    # akun selisih: kebanyakan akun laba rugi mata uang company
    accounts = ["COGS"] * 10 + ["Expense"] * 10 + ["Suspense", "Expense USD"]
    items, sles = [], []
    for i in range(1, rng.randint(1, 3) + 1):
        item = {
            "name": f"r{i}", "idx": i, "item_code": rng.choice(list(ITEMS)),
            "expense_account": pick(rng, 0.95, accounts), "cost_center": pick(rng, 0.95, ["Main", "Branch"]),
            "warehouse": rng.choice(LEAVES), "is_opening": pick(rng, 0.1, ["Yes", "No"]),
            "project": pick(rng, 0.2, ["P-ROW"]),
            "target_warehouse": rng.choice(LEAVES) if doc["is_internal_customer"] or rng.random() < 0.1 else None,
        }
        items.append(item)
        for _ in range(rng.choice([0, 1, 1, 1, 2])):
            roll = rng.random()
            warehouse = item["warehouse"] if roll < 0.9 else rng.choice(["Zone", "Loose", "W2"])
            sles.append(Dict(
                name=f"SLE-{len(sles) + 1:04}", voucher_detail_no=item["name"], item_code=item["item_code"],
                warehouse=warehouse, project=pick(rng, 0.15, ["P-SLE"]),
                stock_value_difference=round(rng.uniform(-90000, 90000), rng.choice([0, 2, 3, 6])),
            ))
    doc["items"] = items
    options = {
        "default_expense_account": pick(rng, 0.2, ["Expense"]),
        "default_cost_center": pick(rng, 0.2, ["Main"]),
        "enforce_pl_expense_account": rng.random() < 0.5,
        "book_expenses_added_to_stock": rng.random() < 0.4,
    }
    return {"doc": doc, "sles": sles, "options": options}


def run(case):
    frappe.flags.clear()
    data = Dict(json.loads(json.dumps(case["doc"])))
    data["items"] = [Dict(row) for row in data["items"]]
    doc = Doc(data, [Dict(s) for s in case["sles"]])
    composer = ns["BaseStockGLComposer"](doc)
    options = case["options"]
    composer.enforce_pl_expense_account = options["enforce_pl_expense_account"]
    composer.book_expenses_added_to_stock = options["book_expenses_added_to_stock"]
    try:
        entries = composer.compose(None, options["default_expense_account"], options["default_cost_center"])
    except Thrown as e:
        return {"error": str(e)}
    return {"gl": [{f: e.get(f) for f in ENTRY_FIELDS + AMOUNT_FIELDS if e.get(f) is not None} for e in entries]}


def main():
    rng = random.Random(SEED)
    worlds = []
    for _ in range(WORLDS):
        make_world(rng)
        saved = {k: world[k] for k in ("stock_accounts", "company", "warehouses", "defaults", "book_stock_expense")}
        cases = []
        for _ in range(8):
            case = make_case(rng)
            case["result"] = run(case)
            cases.append(case)
        worlds.append({**saved, "cases": cases})
    with open(out_path, "w", encoding="utf-8", newline="\n") as f:
        json.dump({"seed": SEED, "stock_accounts": STOCK_ACCOUNTS, "other_accounts": OTHER_ACCOUNTS,
                   "warehouses": WAREHOUSES, "items": ITEMS, "worlds": worlds}, f, separators=(",", ":"),
                  sort_keys=True)
        f.write("\n")
    results = [c["result"] for w in worlds for c in w["cases"]]
    errors = [r["error"] for r in results if "error" in r]
    print(f"{len(results)} kasus, {sum(bool(r.get('gl')) for r in results)} dengan baris GL, {len(errors)} error")
    kinds = {}
    for e in errors:
        kinds[e[:30]] = kinds.get(e[:30], 0) + 1
    print(kinds)
    entries = [e for r in results for e in r.get("gl", [])]
    print(f"{len(entries)} baris, {sum('Rounding' in e['remarks'] for e in entries)} pembulatan, "
          f"{sum('Expenses Added' in e['remarks'] for e in entries)} expenses added")


main()
