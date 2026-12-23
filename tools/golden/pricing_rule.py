"""Golden test `erp_transactions::pricing_rule`: Pricing Rule dan baris transaksi acak dijalankan oleh fungsi asli
`pricing_rule.py`/`utils.py` ERPNext (`get_pricing_rule_for_item` dan seluruh pemilihan aturan), lalu dibandingkan
dengan Rust.

Query SQL asli dijalankan di SQLite (dalam memori). Yang ditiru: akses master (Item, grup, gudang, Customer,
Supplier), cache `frappe.db`, `get_conversion_factor` (dari tabel UOM Item). Tidak dicakup (diuji skenario di
Rust): aturan kumulatif, ekspresi `condition`, aturan Rate yang dicabut, dan saran bernilai uang.

Pemakaian:
    python -I -B tools/golden/pricing_rule.py <frappe/frappe> <erpnext/erpnext> <keluaran.json> [dunia] [seed]
"""

import copy
import datetime
import json
import math
import os
import random
import re
import sqlite3
import sys
import types
from decimal import ROUND_HALF_UP, Decimal

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from frappe_stub import Dict, load_functions  # noqa: E402

frappe_dir, erpnext_dir, out_path = sys.argv[1:4]
WORLDS = int(sys.argv[4]) if len(sys.argv) > 4 else 150
SEED = int(sys.argv[5]) if len(sys.argv) > 5 else 2026
TODAY = datetime.date(2026, 12, 23)

# master tetap: {nama: (lft, rgt, is_group, induk)}
TREES = {
    "Item Group": {"All Items": (1, 8, 1, None), "Products": (2, 7, 1, "All Items"), "Gadgets": (3, 4, 0, "Products"),
                   "Tools": (5, 6, 0, "Products")},
    "Warehouse": {"All WH": (1, 6, 1, None), "Stores": (2, 3, 0, "All WH"), "Finished": (4, 5, 0, "All WH")},
    "Customer Group": {"All CG": (1, 4, 1, None), "Retail": (2, 3, 0, "All CG")},
    "Territory": {"All Areas": (1, 4, 1, None), "Java": (2, 3, 0, "All Areas")},
    "Supplier Group": {"All SG": (1, 4, 1, None), "Local": (2, 3, 0, "All SG")},
}
ITEMS = {
    "I1": {"item_group": "Gadgets", "brand": "B1", "variant_of": None, "uoms": {"Nos": 1, "Box": 12}},
    "I1-V": {"item_group": "Gadgets", "brand": "B1", "variant_of": "I1", "uoms": {"Nos": 1, "Box": 10}},
    "I2": {"item_group": "Tools", "brand": "B2", "variant_of": None, "uoms": {"Nos": 1}},
    "F1": {"item_group": "Products", "brand": None, "variant_of": None, "uoms": {"Nos": 1, "Box": 6}},
}
CUSTOMERS = {"C1": ("Retail", "Java"), "C2": ("All CG", "All Areas")}
SUPPLIERS = {"S1": "Local", "S2": "All SG"}

TEXT_FIELDS = ["apply_on", "price_or_product_discount", "warehouse", "apply_rule_on_other", "other_item_code",
               "other_item_group", "other_brand", "customer", "customer_group", "territory", "sales_partner",
               "campaign", "supplier", "supplier_group", "valid_from", "valid_upto", "company", "currency",
               "margin_type", "rate_or_discount", "for_price_list", "free_item", "free_item_uom", "priority",
               "condition", "title"]
NUMBER_FIELDS = ["disable", "mixed_conditions", "is_cumulative", "coupon_code_based", "selling", "buying", "min_qty",
                 "max_qty", "min_amt", "max_amt", "margin_rate_or_amount", "rate", "discount_amount",
                 "discount_percentage", "same_item", "free_qty", "free_item_rate", "threshold_percentage",
                 "apply_multiple_pricing_rules", "apply_discount_on_rate", "validate_applied_rule", "is_recursive",
                 "round_free_qty", "recurse_for", "apply_recursion_over", "has_priority", "dont_enforce_free_item_qty"]
FLOAT_FIELDS = ["min_qty", "max_qty", "min_amt", "max_amt", "margin_rate_or_amount", "rate", "discount_amount",
                "discount_percentage", "free_qty", "free_item_rate", "threshold_percentage", "recurse_for",
                "apply_recursion_over"]
CHILDREN = {"Item Code": ("items", "item_code"), "Item Group": ("item_groups", "item_group"),
            "Brand": ("brands", "brand")}

env = Dict(rules={}, coupons={}, messages=[], db=None, rounding="Banker's Rounding (legacy)")


class Thrown(Exception):
    pass


def throw(msg, *args, **kwargs):
    raise Thrown(str(msg))


class Rule(Dict):
    pass


class Doc(Dict):
    def __init__(self, values):
        super().__init__(values)
        self["items"] = [Dict(r) for r in values.get("items", [])]

    @property
    def items(self):  # `dict.items` menutupi atribut tabel `items`
        return self["items"]


def sql(query, values=None, as_dict=False, **kwargs):
    query = re.sub(r"%\((\w+)\)s", r":\1", query)
    child = re.search(r"`tabPricing Rule (Item Code|Item Group|Brand)`", query)
    if child and "order by" in query:
        query += f", {child.group(0)}.idx"  # baris anak aturan yang sama urut idx
    cursor = env.db.execute(query, values or {})
    names = [c[0] for c in cursor.description]
    return [Rule(zip(names, row)) for row in cursor.fetchall()]


def get_value(doctype, name, fields=None, *args, **kwargs):
    if doctype in TREES:
        node = TREES[doctype].get(name)
        return (node[0], node[1]) if node else None
    return None


def exists(doctype, name=None):
    if doctype == "Pricing Rule" and isinstance(name, dict):
        return any(all(r.get(k) == v for k, v in name.items()) for r in env.rules.values())
    if doctype == "Pricing Rule":
        return name in env.rules
    return name == "exists-row"


def node_row(doctype, name):
    lft, rgt, is_group, parent = TREES[doctype][name]
    return Dict(name=name, lft=lft, rgt=rgt, is_group=is_group, parent=parent)


def get_all(doctype, filters=None, fields=None, pluck=None, **kwargs):
    rows = [node_row(doctype, n) for n in TREES[doctype]]
    ops = {"<=": lambda a, b: a <= b, ">=": lambda a, b: a >= b}
    for field, (op, value) in (filters or {}).items():
        rows = [r for r in rows if ops[op](r[field], value)]
    return [r[pluck] for r in rows] if pluck else rows


def get_list(doctype, filters, field, **kwargs):
    return [[n] for n, node in TREES[doctype].items() if node[2] and not node[3]]


def item_row(code):
    item = ITEMS.get(code)
    if not item:
        return None
    return Dict(item_name=code, description=f"Item {code}", stock_uom="Nos", variant_of=item["variant_of"],
                item_group=item["item_group"], brand=item["brand"])


def get_cached_value(doctype, name, fields, as_dict=False):
    if doctype == "Item":
        row = item_row(name)
    elif doctype == "Customer":
        row = Dict(zip(("customer_group", "territory"), CUSTOMERS[name])) if name in CUSTOMERS else None
    elif doctype == "Supplier":
        row = Dict(supplier_group=SUPPLIERS.get(name))
    elif doctype == "Item Group":
        row = node_row(doctype, name)
    elif doctype == "Coupon Code":
        row = Dict(pricing_rule=env.coupons.get(name))
    elif doctype == "Pricing Rule":
        row = env.rules.get(name)
    else:
        raise KeyError(doctype)
    if row is None:
        return None
    if as_dict:
        return Dict({f: row.get(f) for f in fields})
    if isinstance(fields, (list, tuple)):
        return [row.get(f) for f in fields]
    return row.get(fields)


def get_cached_doc(doctype, name):
    assert doctype == "Pricing Rule"
    return Rule(env.rules[name])


def get_doc(value, name=None):
    return Doc(value) if isinstance(value, dict) else get_cached_doc(value, name)


def get_conversion_factor(item_code, uom, throw_if_missing=False):
    item = ITEMS.get(item_code)
    if not item or uom == "Nos":
        return {"conversion_factor": 1.0}
    factor = item["uoms"].get(uom) or (ITEMS.get(item["variant_of"]) or {}).get("uoms", {}).get(uom)
    return {"conversion_factor": float(factor or 1.0)}


def parse_json(value):
    return json.loads(value) if isinstance(value, str) else value


def as_json(obj):
    return json.dumps(obj, indent=1, sort_keys=True, separators=(",", ": "))


value_cache = {}
frappe = Dict(
    throw=throw,
    _dict=Dict,
    flags=Dict(),
    parse_json=parse_json,
    as_json=as_json,
    msgprint=lambda msg, *a, **k: env.messages.append(str(msg)),
    get_cached_value=get_cached_value,
    get_cached_doc=get_cached_doc,
    get_doc=get_doc,
    get_all=get_all,
    get_value=lambda *a, **k: None,
    bold=lambda x: f"<strong>{x}</strong>",
    scrub=lambda x: x.replace(" ", "_").replace("-", "_").lower(),
    get_system_settings=lambda key: env.rounding if key == "rounding_method" else None,
    db=Dict(sql=sql, get_value=get_value, exists=exists, escape=lambda s: "'" + str(s).replace("'", "''") + "'",
            value_cache=value_cache, get_list=get_list, count=lambda *a, **k: len(env.rules)),
)
ns = {
    "frappe": frappe, "math": math, "Decimal": Decimal, "ROUND_HALF_UP": ROUND_HALF_UP, "json": json, "copy": copy,
    "datetime": datetime, "_": lambda msg, *a, **k: msg, "throw": throw, "bold": frappe.bold,
    "get_link_to_form": lambda doctype, name: name, "fmt_money": lambda amount, **k: str(amount),
    "get_conversion_factor": get_conversion_factor, "DATE_FORMAT": "%Y-%m-%d",
    "DATETIME_FORMAT": "%Y-%m-%d %H:%M:%S.%f", "today": lambda: TODAY.isoformat(),
    "now_datetime": lambda: datetime.datetime.combine(TODAY, datetime.time(8)), "DateTimeLikeObject": object,
    "ParserError": ValueError, "parser": None,
}
load_functions(
    os.path.join(frappe_dir, "utils", "data.py"),
    ["flt", "cint", "cstr", "rounded", "_bankers_rounding_legacy", "_round_away_from_zero", "_bankers_rounding",
     "getdate", "is_invalid_date_string"],
    ns,
)
load_functions(os.path.join(erpnext_dir, "setup", "doctype", "item_group", "item_group.py"),
               ["get_child_item_groups"], ns)
RULE_DIR = os.path.join(erpnext_dir, "accounts", "doctype", "pricing_rule")
frappe.ValidationError = Exception
load_functions(
    os.path.join(RULE_DIR, "utils.py"),
    ["MultiplePricingRuleConflict", "apply_on_table", "has_enabled_pricing_rules", "get_pricing_rules",
     "sorted_by_priority", "filter_pricing_rule_based_on_condition", "_get_pricing_rules",
     "apply_multiple_pricing_rules", "_get_tree_conditions", "get_other_conditions", "filter_pricing_rules",
     "validate_quantity_and_amount_for_suggestion", "filter_pricing_rules_for_qty_amount",
     "get_qty_and_rate_for_mixed_conditions", "is_row_being_priced", "get_qty_and_rate_for_other_item",
     "get_applied_pricing_rules", "get_product_discount_rule", "get_pricing_rule_items"],
    ns,
)
load_functions(
    os.path.join(RULE_DIR, "pricing_rule.py"),
    ["get_pricing_rule_for_item", "select_pricing_rules", "update_args_for_pricing_rule", "get_pricing_rule_details",
     "apply_price_discount_rule", "apply_pricing_rule_margin", "reset_pricing_rule_details",
     "notify_removed_pricing_rules", "set_transaction_type"],
    ns,
)
# `get_pricing_rule_for_item` meng-import fungsi utils di dalam badannya
for name in ["erpnext", "erpnext.accounts", "erpnext.accounts.doctype", "erpnext.accounts.doctype.pricing_rule",
             "erpnext.accounts.doctype.pricing_rule.utils"]:
    sys.modules[name] = types.ModuleType(name)
for name in ["get_applied_pricing_rules", "get_pricing_rule_items", "get_product_discount_rule", "get_pricing_rules"]:
    setattr(sys.modules["erpnext.accounts.doctype.pricing_rule.utils"], name, ns[name])


def pick(rng, chance, values, default=None):
    return rng.choice(values) if rng.random() < chance else default


def make_rule(rng, index):
    rule = {f: None for f in TEXT_FIELDS} | {f: 0 for f in NUMBER_FIELDS}
    apply_on = rng.choice(["Item Code"] * 4 + ["Item Group", "Item Group", "Brand"])
    table, field = CHILDREN[apply_on]
    values = {"item_code": ["I1", "I1", "I2", "F1", "I1-V"], "item_group": ["Gadgets", "Products", "All Items", "Tools"],
              "brand": ["B1", "B1", "B2"]}[field]
    rows = [{"idx": i + 1, field: v, "uom": pick(rng, 0.2, ["Nos", "Box"])}
            for i, v in enumerate(rng.sample(values, rng.choice([1, 1, 2])))]
    selling = rng.choice([1, 1, 1, 0])
    kind = rng.choice(["Discount Percentage"] * 3 + ["Discount Amount", "Rate"])
    rule.update(
        name=f"PRLE-{index:04d}", title=f"Skema {index}", apply_on=apply_on, selling=selling,
        buying=1 - selling if rng.random() < 0.8 else 1, price_or_product_discount=rng.choice(["Price"] * 5 + ["Product"]),
        rate_or_discount=kind, currency=rng.choice(["IDR", "IDR", "IDR", "USD"]),
        discount_percentage=rng.choice([5, 10, 12.5, 33.333]) if kind == "Discount Percentage" else 0,
        discount_amount=rng.choice([0, 5, 7.77, 250]) if kind == "Discount Amount" else 0,
        rate=rng.choice([0, 75, 99.99, 1200]) if kind == "Rate" else 0,
        margin_type=pick(rng, 0.2, ["Percentage", "Amount"]), disable=1 if rng.random() < 0.05 else 0,
    )
    if rule["margin_type"]:
        rule["margin_rate_or_amount"] = rng.choice([5, 10, 25.5])
    for name, chance, choices in [
        ("company", 0.15, ["_C", "_Other"]), ("customer", 0.1, ["C1", "C2"]), ("supplier", 0.1, ["S1", "S2"]),
        ("customer_group", 0.12, ["Retail", "All CG"]), ("territory", 0.1, ["Java", "All Areas"]),
        ("supplier_group", 0.1, ["Local", "All SG"]), ("warehouse", 0.12, ["Stores", "All WH"]),
        ("for_price_list", 0.15, ["Standard", "Grosir"]), ("sales_partner", 0.05, ["Mitra"]),
        ("campaign", 0.05, ["Promo"]), ("valid_from", 0.2, ["2026-01-01", "2026-12-01", "2027-01-01"]),
        ("valid_upto", 0.15, ["2026-12-31", "2026-06-30"]),
    ]:
        rule[name] = pick(rng, chance, choices)
    if rng.random() < 0.45:
        rule["priority"] = rng.choice(["1", "2", "3", "10"])
    if rng.random() < 0.35:
        rule["apply_multiple_pricing_rules"] = 1
    if rule["priority"] and rng.random() < 0.2:
        rule["has_priority"] = 1
    rule["apply_discount_on_rate"] = 1 if rng.random() < 0.2 else 0
    rule["validate_applied_rule"] = 1 if rng.random() < 0.06 else 0
    rule["coupon_code_based"] = 1 if rng.random() < 0.08 else 0
    if rng.random() < 0.25:
        rule["min_qty"] = rng.choice([2, 5, 12])
        rule["max_qty"] = pick(rng, 0.4, [10, 24, 100], 0)
        rule["threshold_percentage"] = pick(rng, 0.4, [20, 60], 0)
    if rng.random() < 0.12:
        rule["min_amt"] = rng.choice([100, 500, 2000])
        rule["max_amt"] = pick(rng, 0.4, [1000, 5000], 0)
        rule["threshold_percentage"] = 0
    if rng.random() < 0.08:
        rule["mixed_conditions"] = 1
    elif rng.random() < 0.08:
        other = rng.choice(["Item Code", "Item Group", "Brand"])
        rule["apply_rule_on_other"] = other
        key = CHILDREN[other][1]
        rule[f"other_{key}"] = rng.choice({"item_code": ["I2", "F1"], "item_group": ["Tools"], "brand": ["B2"]}[key])
    if rule["price_or_product_discount"] == "Product":
        rule["same_item"] = 1 if rng.random() < 0.4 else 0
        rule["free_item"] = None if rule["same_item"] else rng.choice(["F1", "I2"])
        rule["free_qty"] = rng.choice([0, 1, 2])
        rule["free_item_rate"] = rng.choice([0, 0, 10])
        rule["free_item_uom"] = pick(rng, 0.2, ["Box"])
        rule["dont_enforce_free_item_qty"] = 1 if rng.random() < 0.15 else 0
        if rng.random() < 0.3:
            rule.update(is_recursive=1, recurse_for=rng.choice([2, 3, 5]), round_free_qty=rng.choice([0, 1]),
                        apply_recursion_over=rng.choice([0, 0, 2]))
    rule[table] = rows
    return rule


def make_query(rng, rules):
    selling = rng.random() < 0.75
    parenttype = rng.choice(["Sales Order", "Sales Invoice"] if selling else ["Purchase Order", "Purchase Invoice"])
    code = rng.choice(["I1", "I1", "I1", "I1-V", "I2", "F1"])
    uom = rng.choice(["Nos", "Nos", "Box"])
    factor = get_conversion_factor(code, uom)["conversion_factor"]
    qty = rng.choice([1, 2, 3, 5, 11, 12, 30, 2.5])
    args = {
        "doctype": f"{parenttype} Item", "parenttype": parenttype, "parent": "DOC-1", "name": "row-1",
        "child_docname": "row-1", "idx": 1, "transaction_type": "selling" if selling else "buying",
        "item_code": code, "qty": qty, "stock_qty": qty * factor, "conversion_factor": factor, "uom": uom,
        "price_list_rate": rng.choice([0, 50, 100, 100, 1234.56]), "company": "_C",
        "currency": rng.choice(["IDR", "IDR", "IDR", "USD"]), "transaction_date": "2026-12-23",
    }
    if selling:
        args["customer"] = rng.choice(["C1", "C1", "C2"])
    else:
        args["supplier"] = rng.choice(["S1", "S1", "S2"])
    for name, chance, choices in [("warehouse", 0.5, ["Stores", "Finished"]), ("price_list", 0.6, ["Standard", "Grosir"]),
                                  ("sales_partner", 0.05, ["Mitra"]), ("campaign", 0.05, ["Promo"]),
                                  ("coupon_code", 0.15, list(env.coupons) or [None])]:
        value = pick(rng, chance, choices)
        if value:
            args[name] = value
    applicable = [r["name"] for r in rules if r["rate_or_discount"] != "Rate"]
    if applicable and rng.random() < 0.2:
        names = rng.sample(applicable, min(len(applicable), rng.choice([1, 1, 2])))
        args["pricing_rules"] = rng.choice([as_json(names), ",".join(names)])
        if rng.random() < 0.3:
            args["ignore_pricing_rule"] = 1
            args["name"] = rng.choice(["exists-row", "row-1"])
    if rng.random() < 0.03:
        args["is_free_item"] = 1

    doc = None
    # Python butuh dokumen untuk aturan rekursif
    if rng.random() < 0.5 or any(r["is_recursive"] for r in rules):
        rows = [{"idx": 1, "name": "row-1", "item_code": code, "qty": qty, "stock_qty": args["stock_qty"],
                 "conversion_factor": factor, "price_list_rate": args["price_list_rate"], "rate": 0,
                 "item_group": ITEMS[code]["item_group"], "brand": ITEMS[code]["brand"], "is_free_item": 0,
                 "pricing_rules": args.get("pricing_rules")}]
        for i in range(2, rng.randint(2, 4)):
            other = rng.choice(list(ITEMS))
            amount = rng.choice([0, 1, 4, 20])
            rows.append({"idx": i, "name": f"row-{i}", "item_code": other, "qty": amount, "stock_qty": amount,
                         "conversion_factor": rng.choice([0, 1]), "price_list_rate": rng.choice([0, 40, 100]),
                         "rate": rng.choice([0, 30]), "item_group": ITEMS[other]["item_group"],
                         "brand": ITEMS[other]["brand"], "is_free_item": 1 if rng.random() < 0.1 else 0,
                         "pricing_rules": None})
        doc = {"doctype": parenttype, "name": "DOC-1", "schedule_date": "2027-01-05",
               "delivery_date": "2027-01-09", "items": rows}
    return {"args": args, "doc": doc}


def load_world(rules, coupons):
    env.rules = {r["name"]: Rule(r) for r in rules}
    env.coupons = coupons
    env.db = sqlite3.connect(":memory:")
    columns = ["name", *TEXT_FIELDS, *NUMBER_FIELDS]
    env.db.execute(f"create table `tabPricing Rule` ({', '.join(columns)})")
    for doctype, (table, field) in CHILDREN.items():
        env.db.execute(f"create table `tabPricing Rule {doctype}` (parent, idx, {field}, uom)")
    for rule in rules:
        env.db.execute(f"insert into `tabPricing Rule` values ({', '.join('?' * len(columns))})",
                       [rule[c] for c in columns])
        for doctype, (table, field) in CHILDREN.items():
            for row in rule.get(table, []):
                env.db.execute(f"insert into `tabPricing Rule {doctype}` values (?, ?, ?, ?)",
                               (rule["name"], row["idx"], row[field], row["uom"]))


def run(query):
    env.messages = []
    frappe.flags.clear()
    value_cache.clear()
    value_cache["Pricing Rule"] = {}
    args = Dict(json.loads(json.dumps(query["args"])))
    doc = json.loads(json.dumps(query["doc"]))
    try:
        details = ns["get_pricing_rule_for_item"](args, doc=doc)
    except Thrown as e:
        return {"error": str(e)}
    return {"details": details, "messages": env.messages}


def main():
    rng = random.Random(SEED)
    worlds = []
    for _ in range(WORLDS):
        rules = [make_rule(rng, i + 1) for i in range(rng.randint(1, 7))]
        for rule in rules:
            # kolom Float di basis data: Python menerima float ("10.0" pada pesan saran)
            rule.update({f: float(rule[f]) for f in FLOAT_FIELDS if rule[f] is not None})
        coupons = {r["name"].replace("PRLE", "KUPON"): r["name"] for r in rules if r["coupon_code_based"]}
        load_world(rules, coupons)
        queries = []
        for _ in range(12):
            query = make_query(rng, rules)
            query["result"] = run(query)
            queries.append(query)
        worlds.append({"rules": rules, "coupons": coupons, "queries": queries})
    with open(out_path, "w", encoding="utf-8", newline="\n") as f:
        json.dump({"seed": SEED, "trees": TREES, "items": ITEMS, "customers": CUSTOMERS, "suppliers": SUPPLIERS,
                   "worlds": worlds}, f, separators=(",", ":"), sort_keys=True)
        f.write("\n")
    results = [q["result"] for w in worlds for q in w["queries"]]
    applied = sum(bool(r.get("details", {}).get("has_pricing_rule")) for r in results)
    print(f"{len(results)} kasus, {applied} menerapkan aturan, "
          f"{sum('error' in r for r in results)} error, {sum(bool(r.get('messages')) for r in results)} dengan pesan")


main()
