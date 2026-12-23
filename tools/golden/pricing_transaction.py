"""Golden test `erp_transactions::pricing_transaction`: dokumen dan Pricing Rule tingkat transaksi acak dijalankan
oleh fungsi asli `apply_pricing_rule_on_transaction` (dan pembantunya) dari `utils.py` ERPNext.

Yang ditiru: query aturan (syarat pihak/tanggal diuji golden `pricing_rule`), `calculate_taxes_and_totals` untuk
dokumen tanpa pajak, dan penyusunan ulang jadwal pembayaran. Tidak dicakup (skenario Rust): aturan barang gratis.

Pemakaian:
    python -I -B tools/golden/pricing_transaction.py <frappe/frappe> <erpnext/erpnext> <keluaran.json> [dunia] [seed]
"""

import copy
import json
import os
import random
import sys
import types

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from frappe_stub import Dict, load_functions  # noqa: E402

frappe_dir, erpnext_dir, out_path = sys.argv[1:4]
WORLDS = int(sys.argv[4]) if len(sys.argv) > 4 else 25
SEED = int(sys.argv[5]) if len(sys.argv) > 5 else 2026
DOCS = 16
DISCOUNTS = ["additional_discount_percentage", "discount_amount"]

env = Dict(rules={}, coupons={}, messages=[])


def flt(value, precision=None):
    value = float(value or 0)
    # nilai golden hanya punya pecahan yang tepat di biner atau jauh dari batas pembulatan
    return value if precision is None else round(value, precision)


def sql(query, values=None, as_dict=0, **kwargs):
    rules = [Dict(r) for r in env.rules.values() if not r["disable"]]
    if "pricing_rule" in values:
        return [r for r in rules if r.name == values["pricing_rule"] and r.coupon_code_based
                and r.price_or_product_discount == "Price"]
    return [r for r in rules if (r.for_price_list or "") in (values["price_list"], "")]


class Doc(Dict):
    def __init__(self, values, before=None):
        super().__init__(copy.deepcopy(values))
        self["items"] = [Dict(r) for r in self["items"]]
        self["pricing_rules"] = [Dict(r) for r in self["pricing_rules"]]
        object.__setattr__(self, "before", before)

    @property
    def items(self):
        return self["items"]

    @property
    def meta(self):
        return types.SimpleNamespace(has_field=lambda field: True)

    def set(self, key, value):
        self[key] = value

    def append(self, key, value):
        self[key].append(Dict(value))

    def remove(self, row):
        self["items"] = [r for r in self["items"] if r is not row]

    def get_doc_before_save(self):
        return object.__getattribute__(self, "before")

    def precision(self, field):
        return 3 if field == "additional_discount_percentage" else 2

    def calculate_taxes_and_totals(self):
        total = sum(flt(r.qty * r.rate, 2) for r in self["items"])
        if self.additional_discount_percentage:
            self["discount_amount"] = flt(total * self.additional_discount_percentage / 100, 2)
        self["grand_total"] = flt(total - flt(self.discount_amount), 2)


class Schedule:
    def __init__(self, doc):
        pass

    def validate_all_documents_schedule(self):
        pass


for name in ["erpnext", "erpnext.accounts", "erpnext.accounts.services"]:
    sys.modules[name] = types.ModuleType(name)
module = types.ModuleType("erpnext.accounts.services.payment_schedule")
module.PaymentScheduleService = Schedule
sys.modules[module.__name__] = module

frappe = types.SimpleNamespace(
    _dict=Dict,
    db=types.SimpleNamespace(sql=sql, get_value=lambda dt, name, field: env.coupons.get(name)),
    msgprint=lambda message, **kwargs: env.messages.append(message),
    safe_eval=eval,
)
ns = {
    "frappe": frappe,
    "flt": flt,
    "cint": lambda v: int(v or 0),
    "_": lambda s: s,
    "get_link_to_form": lambda doctype, name: name,
    "get_other_conditions": lambda conditions, values, doc: conditions,
    "get_conversion_factor": None,
}
load_functions(
    os.path.join(erpnext_dir, "accounts", "doctype", "pricing_rule", "utils.py"),
    ["apply_pricing_rule_on_transaction", "get_transaction_pricing_rules", "set_transaction_pricing_rules",
     "is_transaction_discount_changed", "remove_transaction_discount", "remove_free_item",
     "is_coupon_of_pricing_rule", "filter_pricing_rules_for_qty_amount", "filter_pricing_rule_based_on_condition"],
    ns,
)


def rule(rng, name):
    field = rng.choice(["discount_percentage", "discount_amount", "both"])
    return {
        "name": name,
        "apply_on": "Transaction",
        "price_or_product_discount": "Price",
        "disable": int(rng.random() < 0.1),
        "selling": 1,
        "coupon_code_based": int(rng.random() < 0.3),
        "validate_applied_rule": int(rng.random() < 0.2),
        "for_price_list": rng.choice(["", "", "", "Jual", "Lain"]),
        "apply_discount_on": rng.choice(["Grand Total", "Net Total"]),
        "discount_percentage": float(rng.choice([5, 10, 12.5])) if field != "discount_amount" else 0.0,
        "discount_amount": float(rng.choice([5, 20, 40])) if field != "discount_percentage" else 0.0,
        "min_qty": float(rng.choice([0, 0, 0, 3])),
        "max_qty": float(rng.choice([0, 0, 0, 6])),
        "min_amt": float(rng.choice([0, 0, 0, 500])),
        "max_amt": float(rng.choice([0, 0, 0, 900])),
    }


def document(rng, names, with_rows):
    items = [{"item_code": f"I{i}", "qty": rng.choice([1, 2, 4]), "rate": rng.choice([100, 200, 250])}
             for i in range(rng.choice([1, 2]))]
    total = sum(r["qty"] * r["rate"] for r in items)
    percentage = rng.choice([0, 0, 0, 5, 10, 12.5])
    amount = flt(total * percentage / 100, 2) if percentage else rng.choice([0, 0, 5, 20, 40])
    rows = []
    if with_rows:
        rows = [{"pricing_rule": n, "rule_applied": 1} for n in names if rng.random() < 0.3]
        if rng.random() < 0.3:
            rows.append({"pricing_rule": "BARIS", "item_code": "I0", "rule_applied": 1})
    return {
        "name": "SI-1",
        "transaction_date": "2026-12-23",
        "currency": "IDR",
        "conversion_rate": 1.0,
        "selling_price_list": "Jual",
        "items": items,
        "total_qty": sum(r["qty"] for r in items),
        "total": total,
        "grand_total": flt(total - amount, 2),
        "apply_discount_on": "Grand Total",
        "additional_discount_percentage": percentage,
        "discount_amount": amount,
        "coupon_code": rng.choice(["", "", "K1", "K2"]),
        "ignore_pricing_rule": 0,
        "pricing_rules": rows,
    }


def run(doc, before):
    env.messages = []
    target = Doc(doc, Doc(before) if before else None)
    ns["apply_pricing_rule_on_transaction"](target)
    out = {key: target.get(key) for key in DISCOUNTS + ["apply_discount_on", "grand_total"]}
    out["pricing_rules"] = [[r.pricing_rule, r.item_code or ""] for r in target["pricing_rules"]]
    out["messages"] = env.messages
    return out


rng = random.Random(SEED)
worlds = []
for _ in range(WORLDS):
    names = [f"R{i}" for i in range(1, rng.choice([1, 2, 2, 3]) + 1)]
    env.rules = {n: rule(rng, n) for n in names}
    env.coupons = {code: rng.choice(names) for code in ["K1", "K2"]}
    cases = []
    for _ in range(DOCS):
        before = None
        if rng.random() < 0.6:
            before = document(rng, names, True)
        doc = document(rng, names, before is None and rng.random() < 0.3)
        if before and rng.random() < 0.6:
            # penyimpanan ulang tanpa mengubah diskon
            for key in ["items", "total_qty", "total", "grand_total", *DISCOUNTS]:
                doc[key] = copy.deepcopy(before[key])
            doc["pricing_rules"] = copy.deepcopy(before["pricing_rules"])
        cases.append({"doc": doc, "previous": before, "expected": run(doc, before)})
    worlds.append({"rules": list(env.rules.values()), "coupons": env.coupons, "cases": cases})

with open(out_path, "w", encoding="utf-8", newline="\n") as f:
    json.dump({"worlds": worlds}, f, separators=(",", ":"), sort_keys=True)
    f.write("\n")

counts = {"changed": 0, "applied": 0, "removed": 0, "warned": 0, "legacy": 0}
for world in worlds:
    for case in world["cases"]:
        doc, out, before = case["doc"], case["expected"], case["previous"]
        counts["changed"] += any(doc[k] != out[k] for k in DISCOUNTS)
        counts["applied"] += any(not item for _, item in out["pricing_rules"])
        counts["removed"] += any("removed" in m for m in out["messages"])
        counts["warned"] += any("not applied" in m for m in out["messages"])
        counts["legacy"] += bool(before and before["coupon_code"] and before["coupon_code"] != doc["coupon_code"])
print(WORLDS * DOCS, "kasus:", counts)
