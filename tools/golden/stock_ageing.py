"""Golden Stock Ageing: menjalankan FIFOSlots dan format_report_data asli atas ledger acak.

    python -I -B tools/golden/stock_ageing.py <path erpnext> > crates/erp_stock/tests/golden/stock_ageing.json
"""

import datetime
import json
import math
import random
import sys
import types
from itertools import chain, groupby
from operator import itemgetter
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
from frappe_stub import Dict, load_functions

root = Path(sys.argv[1]) / "stock"

# `get_serial_nos_from_bundle` diimpor di dalam method; isinya tidak dipakai karena bundle sudah dilampirkan
for name in ("erpnext", "erpnext.stock", "erpnext.stock.serial_batch_bundle", "erpnext.stock.utils"):
    sys.modules[name] = types.ModuleType(name)
sys.modules["erpnext.stock.serial_batch_bundle"].get_serial_nos_from_bundle = None
sys.modules["erpnext.stock.utils"].get_valuation_method = None


def flt(value, precision=None):
    """`flt` dengan "Banker's Rounding (legacy)", bawaan Frappe."""
    try:
        num = float(value or 0)
    except ValueError:
        num = 0.0
    if precision is None:
        return num
    multiplier = 10**precision
    num = round(num * multiplier if precision else num, 8)
    floor_num = math.floor(num)
    part = num - floor_num
    if not precision and part == 0.5:
        num = floor_num if floor_num % 2 == 0 else floor_num + 1
    elif part == 0.5:
        num = floor_num + 1
    else:
        num = round(num)
    return num / multiplier if precision else num


def as_date(value):
    return value if isinstance(value, datetime.date) else datetime.date.fromisoformat(value)


class Netting:
    lot_changes = {}

    def __init__(self, **kwargs):
        pass

    def net_by_lot(self, rows, **kwargs):
        return rows


class Frappe:
    _dict = Dict


namespace = {
    "frappe": Frappe,
    "flt": flt,
    "cint": lambda v: int(float(v or 0)),
    "date_diff": lambda a, b: (as_date(a) - as_date(b)).days,
    "getdate": as_date,
    "itemgetter": itemgetter,
    "chain": chain,
    "groupby": groupby,
    "AdjustmentNetting": Netting,
    "get_serial_nos": lambda s: [x.strip() for x in s.replace(",", "\n").split("\n") if x.strip()],
}
load_functions(root / "valuation.py", ["round_off_if_near_zero"], namespace)
load_functions(
    root / "report/stock_ageing/stock_ageing.py",
    [
        "Filters",
        "FIFO_POSTING_DATE_INDEX",
        "FIFO_QTY_INDEX",
        "FIFO_DATE_INDEX",
        "FIFO_VALUE_INDEX",
        "BATCH_SLOT_SIZE",
        "BATCH_SLOT_BATCH_INDEX",
        "BATCH_SLOT_VALUATION_INDEX",
        "BATCH_SLOT_QTY_INDEX",
        "BATCH_SLOT_DATE_INDEX",
        "BATCH_SLOT_VALUE_INDEX",
        "PURCHASE_VOUCHER_TYPES",
        "format_report_data",
        "normalize_fifo_queue",
        "get_report_fifo_queue",
        "get_batch_report_slot",
        "get_report_row",
        "get_average_age",
        "get_slot_qty",
        "get_range_age",
        "get_age_bucket_index",
        "add_to_range_bucket",
        "is_batch_slot",
        "is_qty_slot",
        "FIFOSlots",
    ],
    namespace,
)
namespace["get_float_precision"] = lambda: 3


class Slots(namespace["FIFOSlots"]):
    def prepare_stock_reco_voucher_wise_count(self):
        self.stock_reco_voucher_wise_count = {}

    def _get_subcontracting_returns(self):
        return set()


def case(rng):
    kind = rng.choice(["plain", "plain", "plain", "batch", "serial"])
    methods = {}
    batchwise = {f"B{i}": rng.random() < 0.6 for i in range(3)}
    items = []
    for i in range(rng.choice([1, 1, 2])):
        code = f"I{i}"
        items.append(code)
        methods[code] = rng.choice(["FIFO", "LIFO", "Moving Average"])
    warehouses = ["W1", "W2"][: rng.choice([1, 2])]
    balance = {}
    held = {}
    day = datetime.date(2026, 1, 1)
    rows = []
    serial_counter = 0
    voucher = 0

    def add(item, warehouse, voucher_type, qty, value, after, rate, **extra):
        rows.append(
            dict(
                item=item,
                warehouse=warehouse,
                posting_date=day.isoformat(),
                voucher_type=voucher_type,
                voucher_no=f"V{voucher}",
                voucher_detail_no=f"D{len(rows)}",
                actual_qty=qty,
                stock_value_difference=value,
                qty_after_transaction=after,
                valuation_rate=rate,
                batch_no=extra.get("batch_no"),
                serial_no=extra.get("serial_no"),
                bundle=extra.get("bundle"),
            )
        )

    for _ in range(rng.randint(2, 14)):
        day += datetime.timedelta(days=rng.choice([0, 1, 5, 17, 40]))
        voucher += 1
        item = rng.choice(items)
        warehouse = rng.choice(warehouses)
        key = (item, warehouse)
        have = balance.get(key, 0)
        rate = rng.choice([10, 12.5, 20, 7])
        op = rng.choice(["in", "in", "out", "out", "repack", "return", "reco"])

        def entry(qty, voucher_type="Stock Entry"):
            nonlocal serial_counter
            after = balance.get(key, 0) + qty
            extra = {}
            if kind == "batch":
                parts = []
                sizes = [abs(qty)]
                if rng.random() < 0.3 and abs(qty) > 1:
                    sizes = [1, abs(qty) - 1]
                for size in sizes:
                    parts.append([rng.choice(list(batchwise)), size, size * rate])
                if len(parts) == 1 and rng.random() < 0.5:
                    extra["batch_no"] = parts[0][0]
                else:
                    extra["bundle"] = {"serials": [], "batches": parts}
            if kind == "serial":
                have_serials = held.setdefault(key, [])
                if qty > 0:
                    serials = [f"S{serial_counter + i}" for i in range(int(qty))]
                    serial_counter += int(qty)
                    have_serials.extend(serials)
                else:
                    serials = have_serials[: int(-qty)]
                    del have_serials[: int(-qty)]
                if rng.random() < 0.5:
                    extra["serial_no"] = "\n".join(serials)
                else:
                    extra["bundle"] = {"serials": serials, "batches": []}
            balance[key] = after
            add(item, warehouse, voucher_type, qty, qty * rate, after, rate, **extra)

        if op == "in" or (op != "reco" and have <= 0):
            entry(rng.randint(1, 8), rng.choice(["Stock Entry", "Purchase Receipt"]))
        elif op == "out":
            limit = have if kind == "serial" or rng.random() < 0.8 else have + 3
            entry(-rng.randint(1, int(limit)))
        elif op == "repack":
            qty = rng.randint(1, int(have))
            entry(-qty)
            entry(qty + (0 if kind == "serial" else rng.choice([0, 0, 2, -1 if qty > 1 else 0])))
        elif op == "return":
            entry(-rng.randint(1, int(have)), "Purchase Receipt")
        elif kind == "plain":
            after = rng.randint(0, 12)
            balance[key] = after
            add(item, warehouse, "Stock Reconciliation", 0, (after - have) * rate, after, rate)
    return dict(
        kind=kind,
        methods=methods,
        batchwise=batchwise,
        rows=rows,
        to_date=(day + datetime.timedelta(days=rng.choice([0, 3, 45]))).isoformat(),
        ranges=rng.choice([[30, 60, 90], [10, 20], [45]]),
    )


def run(data, by_warehouse):
    rows = []
    for r in data["rows"]:
        row = Dict(r)
        row.name = r["item"]
        row.item_name = r["item"]
        row.description = row.item_group = row.brand = row.stock_uom = ""
        row.has_serial_no = 1 if data["kind"] == "serial" else 0
        row.has_batch_no = 1 if data["kind"] == "batch" else 0
        row.posting_date = as_date(r["posting_date"])
        row.batch_no = r["batch_no"]
        row.serial_no = r["serial_no"]
        bundle = row.pop("bundle")
        row.serial_and_batch_bundle = "SBB" if bundle else None
        if bundle:
            row.bundle_serial_nos = list(bundle["serials"])
            row.bundle_batch_nos = [
                [batch.upper(), data["batchwise"][batch], qty, value] for batch, qty, value in bundle["batches"]
            ]
        rows.append(row)
    filters = Dict(show_warehouse_wise_stock=by_warehouse, ranges=data["ranges"], to_date=data["to_date"])
    slots = Slots(filters, rows, ignore_permissions=True)
    slots.batchwise_valuation_by_batch = dict(data["batchwise"])
    slots.valuation_method_by_item = dict(data["methods"])
    details = slots.generate()
    out = []
    for row in namespace["format_report_data"](filters, details, data["to_date"]):
        warehouse = row.pop(5) if by_warehouse else ""
        out.append(
            dict(item=row[0], warehouse=warehouse, qty=row[5], average_age=row[6], ranges=row[7:-3], earliest=row[-3], latest=row[-2])
        )
    return out


rng = random.Random(7040)
cases = []
while len(cases) < 200:
    data = case(rng)
    data["by_warehouse"] = run(data, True)
    data["by_item"] = run(data, False)
    cases.append(data)
print(json.dumps(cases, separators=(",", ":")))
