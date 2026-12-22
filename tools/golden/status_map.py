"""Golden test `erp_transactions::status_updater::get_status`: kondisi `status_map` asli dievaluasi Python atas
dokumen acak.

Pemakaian: python tools/golden/status_map.py <erpnext/erpnext> crates/erp_transactions/tests/golden/status_map.json
"""

import ast
import datetime
import json
import os
import random
import sys

erpnext_dir, out_path = sys.argv[1:3]
with open(os.path.join(erpnext_dir, "controllers", "status_updater.py"), encoding="utf-8") as f:
    tree = ast.parse(f.read())
STATUS_MAP = next(
    ast.literal_eval(n.value) for n in tree.body
    if isinstance(n, ast.Assign) and getattr(n.targets[0], "id", "") == "status_map"
)
TODAY = datetime.date(2026, 12, 22)


class Doc(dict):
    __getattr__ = dict.get


rng = random.Random(3)
STATUSES = ["", "Draft", "Open", "Lost", "Quotation", "Closed", "On Hold", "Stopped", "Opportunity",
            "Lost Quotation", "Queued", "Failed", "To Bill", "Delivered"]


def random_doc():
    percent = lambda: rng.choice([0.0, 0.0, 50.0, 99.99, 100.0, 100.0, 120.0])
    return {
        "status": rng.choice(STATUSES),
        "docstatus": rng.choice([0, 1, 1, 1, 2]),
        "per_delivered": percent(), "per_billed": percent(), "per_received": percent(), "per_ordered": percent(),
        "per_returned": percent(),
        "skip_delivery_note": rng.choice([0, 0, 1]),
        "advance_payment_status": rng.choice(["", "Requested", "Initiated"]),
        "is_return": rng.choice([0, 0, 1]),
        "grand_total": rng.choice([0.0, 100.0]),
        "material_request_type": rng.choice(["Purchase", "Manufacture", "Subcontracting", "Material Transfer",
                                             "Material Issue", "Customer Provided"]),
        "pos_closing_entry": rng.choice(["", "POS-1"]),
        "purpose": rng.choice(["Delivery", "Material Transfer"]),
        "delivery_status": rng.choice(["", "Partly Delivered", "Fully Delivered"]),
        "valid_till": rng.choice([None, "2026-12-21", "2026-12-22", "2027-01-01"]),
    }


METHODS = ["has_lost_quotation", "has_opportunity", "has_quotation", "has_customer", "has_active_quotation",
           "has_ordered_quotation", "is_partially_ordered", "is_fully_ordered", "is_fully_transferred",
           "is_partially_transferred"]


def get_status(doctype, doc, methods):
    for status, cond in reversed(STATUS_MAP[doctype]):
        if not cond:
            return status
        if cond.startswith("eval:"):
            env = {
                "self": Doc(doc),
                "getdate": lambda v: datetime.date.fromisoformat(v),
                "nowdate": lambda: TODAY.isoformat(),
            }
            if eval(cond[5:], env):
                return status
        elif cond in methods:
            return status
    return doc["status"]


cases = []
for doctype in STATUS_MAP:
    for _ in range(150):
        doc = random_doc()
        methods = [m for m in METHODS if rng.random() < 0.12]
        cases.append([doctype, doc, methods, get_status(doctype, doc, methods)])
with open(out_path, "w", encoding="utf-8") as f:
    f.write("[\n" + ",\n".join(json.dumps(c, separators=(",", ":")) for c in cases) + "\n]\n")
print(len(STATUS_MAP), "DocType,", len(cases), "kasus")
