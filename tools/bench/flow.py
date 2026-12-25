"""Uji banding alur beli-jual erpnext-server (Rust, :8001) dengan ERPNext Python (:8000) di bench sungguhan
(workflow `bench.yml`, FRM-11-001). Penjelasan lengkap: docs/sesi/bench-flow.md.

Skenario yang sama dijalankan dua kali di site yang sama, sekali lewat Python lalu sekali lewat Rust:

    Purchase Order -> Purchase Receipt (sebagian, lalu sisanya) -> Purchase Invoice -> Payment Entry (Pay)
    Sales Order -> Delivery Note -> Sales Invoice -> Payment Entry (Receive)

lalu semuanya dibatalkan dengan urutan terbalik. Dokumen dibuat dengan `POST /api/resource/<DocType>`, di-submit
dan dibatalkan dengan `PUT /api/resource/<DocType>/<name>` berisi `docstatus` 1 atau 2 (`update_doc` -> `save`, sah
di Frappe dan di Rust). Baris tautan dikirim eksplisit (purchase_order_item, so_detail, pr_detail, references),
tanpa mapper `make_*`. Semua hasil dibaca lewat Python supaya pembacanya sama.

Setelah setiap langkah dibandingkan: dokumen langkah itu dan dokumen sumbernya (total, status, persen, baris item,
payment_schedule, references), selisih Bin, serta GL Entry, Stock Ledger Entry, dan Payment Ledger Entry voucher
langkah itu. Setelah semua dibatalkan, ledger tiap voucher harus bersih nol di kedua sisi. Beda yang tercatat di
docs/HANDOVER.md dilaporkan sebagai "diketahui" (tidak menggagalkan); beda lain menggagalkan (kode keluar 1).
Fixture (company lewat setup wizard bila site belum punya company, tahun buku, gudang, item, Item Price, supplier,
customer, akun perpetual inventory) disiapkan lewat Python dan aman dijalankan ulang. Hanya pustaka standar.

Di akhir dicetak tabel waktu tiap POST (buat) dan PUT (submit, batal) Python vs Rust. Dengan FLOW_TIMING_ROUNDS=N,
skenario diulang N kali per sisi (urutan sisi bergantian, tanpa perbandingan) dan tabel berisi mediannya; jalan
perbandingan menjadi pemanasan. Pembacaan hasil selalu lewat Python dan tidak diukur.

    python flow.py <keys.json>

URL bisa diganti dengan variabel lingkungan FLOW_PYTHON_URL dan FLOW_RUST_URL.
"""

import json
import os
import re
import statistics
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from collections import defaultdict
from datetime import date, datetime, timedelta, timezone
from types import SimpleNamespace

RUST = os.environ.get("FLOW_RUST_URL", "http://test_site:8001")
PYTHON = os.environ.get("FLOW_PYTHON_URL", "http://test_site:8000")
JAKARTA = timezone(timedelta(hours=7))
SETUP_WIZARD = "/api/method/frappe.desk.page.setup_wizard.setup_wizard.setup_complete"

COMPANY, ABBR, COUNTRY, CURRENCY, TIME_ZONE = "Flow Bench", "FLB", "Indonesia", "IDR", "Asia/Jakarta"
ITEM, UOM = "FLOW-ITEM", "Nos"
SUPPLIER, CUSTOMER = "Flow Supplier", "Flow Customer"
BUYING, SELLING = "Standard Buying", "Standard Selling"
# Dua rate beli supaya FIFO Delivery Note mengambil dua lapis; total sengaja berpecahan supaya pembulatan
# (rounded_total, akun Round Off) ikut teruji: IDR tidak punya smallest_currency_fraction_value.
BUY_RATE, BUY_RATE_2, SELL_RATE = 1250.75, 1300.25, 2000.45
TOL = 1e-6
TIMING_ROUNDS = int(os.environ.get("FLOW_TIMING_ROUNDS") or 0)

TOKEN = ""
TAG = datetime.now(timezone.utc).strftime("%Y%m%d%H%M%S")
failures = []
known_hits = []
notes = set()


class FlowError(Exception):
    pass


def check(name, ok, detail=""):
    print(("ok    " if ok else "GAGAL ") + name + ("" if ok else f"\n      {detail}"))
    if not ok:
        failures.append(name)
    return ok


def info(text):
    print("info  " + text)


def call(base, method, path, body=None, query=None, timeout=120):
    url = base + urllib.parse.quote(path, safe="/")
    if query:
        url += "?" + urllib.parse.urlencode(query)
    headers = {"Accept": "application/json", "Authorization": TOKEN}
    data = None
    if body is not None:
        data = json.dumps(body).encode()
        headers["Content-Type"] = "application/json"
    request = urllib.request.Request(url, data=data, method=method, headers=headers)
    try:
        with urllib.request.urlopen(request, timeout=timeout) as r:
            status, raw, hdrs = r.status, r.read(), r.headers
    except urllib.error.HTTPError as e:
        status, raw, hdrs = e.code, e.read(), e.headers
    except OSError as e:  # koneksi ditolak, timeout
        return 0, f"{type(e).__name__}: {e}", {}
    try:
        payload = json.loads(raw) if raw else None
    except ValueError:
        payload = raw.decode(errors="replace")[:300]
    return status, payload, hdrs


def by_python(hdrs):
    return "gunicorn" in (hdrs.get("Server") or "").lower()


def error_text(status, payload):
    """Status, `exc_type`, dan pesan `_server_messages` (tanpa HTML) dari jawaban error Frappe."""
    if not isinstance(payload, dict):
        return f"{status} {str(payload)[:300]}"
    parts = [str(status), payload.get("exc_type") or ""]
    raw = payload.get("_server_messages")
    if raw:
        try:
            for message in json.loads(raw):
                try:
                    message = json.loads(message)
                except (TypeError, ValueError):
                    pass
                text = message.get("message", "") if isinstance(message, dict) else str(message)
                parts.append(re.sub(r"<[^>]+>", "", str(text)))
        except (TypeError, ValueError):
            parts.append(str(raw)[:300])
    if payload.get("exception"):
        parts.append(str(payload["exception"])[:300])
    return " ".join(p for p in parts if p)


# Pembaca dan penulis lewat Python.


def py_list(doctype, filters, fields, limit=500):
    query = {"filters": json.dumps(filters), "fields": json.dumps(fields), "limit_page_length": limit}
    s, p, _ = call(PYTHON, "GET", f"/api/resource/{doctype}", query=query)
    if s != 200 or not isinstance(p, dict) or not isinstance(p.get("data"), list):
        raise FlowError(f"baca {doctype} lewat Python: {error_text(s, p)}")
    return p["data"]


def py_doc(doctype, name):
    s, p, _ = call(PYTHON, "GET", f"/api/resource/{doctype}/{name}")
    if s == 404:
        return None
    if s != 200 or not isinstance(p, dict) or not isinstance(p.get("data"), dict):
        raise FlowError(f"baca {doctype} {name} lewat Python: {error_text(s, p)}")
    return p["data"]


def py_write(method, path, body, what, timeout=120):
    s, p, _ = call(PYTHON, method, path, body=body, timeout=timeout)
    if s not in (200, 202):
        raise FlowError(f"{what}: {error_text(s, p)}")
    return p.get("data", p.get("message")) if isinstance(p, dict) else None


def first_name(doctype, filters):
    rows = py_list(doctype, filters, ["name"], limit=1)
    return rows[0]["name"] if rows else None


# Fixture (lewat Python, aman dijalankan ulang).


def ensure_company(today):
    if py_doc("Company", COMPANY) is None:
        if not py_list("Company", {}, ["name"], limit=1):
            # Site baru dari `new-site` belum melewati setup wizard: belum ada UOM, grup, price list, company.
            args = {
                "language": "English",
                "country": COUNTRY,
                "timezone": TIME_ZONE,
                "currency": CURRENCY,
                "company_name": COMPANY,
                "company_abbr": ABBR,
                "chart_of_accounts": "Standard",
                "fy_start_date": f"{today.year}-01-01",
                "fy_end_date": f"{today.year}-12-31",
            }
            try:
                result = py_write("POST", SETUP_WIZARD, {"args": args}, "setup wizard", timeout=600)
                info(f"setup wizard: {result}")
            except FlowError as e:
                # Gagal (mis. worker gunicorn kena timeout 120 detik): setup di-rollback, lanjut tanpa setup.
                info(f"{e}; Company dan master dibuat langsung")
        if py_doc("Company", COMPANY) is None:
            # Setup gagal, atau sudah pernah selesai dengan company lain: buat company sendiri.
            company = {
                "company_name": COMPANY,
                "abbr": ABBR,
                "default_currency": CURRENCY,
                "country": COUNTRY,
                "create_chart_of_accounts_based_on": "Standard Template",
                "chart_of_accounts": "Standard",
                "enable_perpetual_inventory": 1,
            }
            py_write("POST", "/api/resource/Company", company, "buat Company")
            info(f"Company {COMPANY} dibuat")
    company = py_doc("Company", COMPANY)
    # Akun yang dipakai alur ini (perpetual inventory, piutang/utang, pendapatan, HPP, pembulatan, kas).
    needed = {
        "default_receivable_account": {"account_type": "Receivable"},
        "default_payable_account": {"account_type": "Payable"},
        "default_income_account": {"account_type": "Income Account"},
        "default_expense_account": {"account_type": "Cost of Goods Sold"},
        "default_inventory_account": {"account_type": "Stock"},
        "stock_received_but_not_billed": {"account_type": "Stock Received But Not Billed"},
        "stock_adjustment_account": {"account_type": "Stock Adjustment"},
        "round_off_account": {"account_type": "Round Off"},
        "default_cash_account": {"account_type": "Cash"},
    }
    changes = {} if company.get("enable_perpetual_inventory") else {"enable_perpetual_inventory": 1}
    for field, filters in needed.items():
        if not company.get(field):
            account = first_name("Account", {"company": COMPANY, "is_group": 0, **filters})
            if field == "default_income_account" and not account:
                account = first_name("Account", {"company": COMPANY, "is_group": 0, "account_name": "Sales"})
            if not account:
                raise FlowError(f"Company {COMPANY}: tidak ada akun untuk {field} ({filters})")
            changes[field] = account
    for field in ("cost_center", "round_off_cost_center"):
        if not company.get(field):
            center = first_name("Cost Center", {"company": COMPANY, "is_group": 0})
            if not center:
                raise FlowError(f"Company {COMPANY}: tidak ada Cost Center untuk {field}")
            changes[field] = center
    if changes:
        py_write("PUT", f"/api/resource/Company/{COMPANY}", changes, "lengkapi akun Company")
        info(f"Company {COMPANY} dilengkapi: {changes}")
        company = py_doc("Company", COMPANY)
    return company


def ensure_fiscal_year(today):
    filters = [
        ["year_start_date", "<=", today.isoformat()],
        ["year_end_date", ">=", today.isoformat()],
        ["disabled", "=", 0],
    ]
    if not py_list("Fiscal Year", filters, ["name"], limit=1):
        year = {"year": str(today.year), "year_start_date": f"{today.year}-01-01",
                "year_end_date": f"{today.year}-12-31"}
        py_write("POST", "/api/resource/Fiscal Year", year, "buat Fiscal Year")
        info(f"Fiscal Year {today.year} dibuat")


def ensure_uom():
    if py_doc("UOM", UOM) is None:
        py_write("POST", "/api/resource/UOM", {"uom_name": UOM, "must_be_whole_number": 1}, "buat UOM")


def ensure_warehouse():
    name = first_name("Warehouse", {"company": COMPANY, "warehouse_name": "Stores", "is_group": 0})
    if name:
        return name
    name = first_name("Warehouse", {"company": COMPANY, "warehouse_name": "Flow Stores", "is_group": 0})
    if name:
        return name
    warehouse = {"warehouse_name": "Flow Stores", "company": COMPANY}
    parent = first_name("Warehouse", {"company": COMPANY, "is_group": 1})
    if parent:
        warehouse["parent_warehouse"] = parent
    return py_write("POST", "/api/resource/Warehouse", warehouse, "buat Warehouse")["name"]


def ensure_price_list(name, currency, buying):
    if py_doc("Price List", name) is None:
        price_list = {"price_list_name": name, "currency": currency, "enabled": 1, "buying": int(buying),
                      "selling": int(not buying)}
        py_write("POST", "/api/resource/Price List", price_list, f"buat Price List {name}")


def ensure_item():
    if py_doc("Item", ITEM) is not None:
        return
    group = first_name("Item Group", {"is_group": 0})
    if not group:
        # Tanpa setup wizard belum ada grup sama sekali.
        parent = first_name("Item Group", {"is_group": 1})
        body = {"item_group_name": "Flow Items", "is_group": 0, **({"parent_item_group": parent} if parent else {})}
        group = py_write("POST", "/api/resource/Item Group", body, "buat Item Group")["name"]
    item = {
        "item_code": ITEM,
        "item_name": "Flow Item",
        "item_group": group,
        "stock_uom": UOM,
        "is_stock_item": 1,
        "include_item_in_manufacturing": 0,
        "valuation_method": "FIFO",
    }
    py_write("POST", "/api/resource/Item", item, "buat Item")


def ensure_item_price(price_list, rate):
    rows = py_list("Item Price", {"item_code": ITEM, "price_list": price_list}, ["name", "price_list_rate"])
    if not rows:
        price = {"item_code": ITEM, "price_list": price_list, "uom": UOM, "price_list_rate": rate}
        py_write("POST", "/api/resource/Item Price", price, f"buat Item Price {price_list}")
    elif abs(float(rows[0]["price_list_rate"] or 0) - rate) > TOL:
        py_write("PUT", f"/api/resource/Item Price/{rows[0]['name']}", {"price_list_rate": rate},
                 f"ubah Item Price {price_list}")


def ensure_party(doctype, name_field, value, kind_field):
    name = first_name(doctype, {name_field: value})
    if name:
        return name
    return py_write("POST", f"/api/resource/{doctype}", {name_field: value, kind_field: "Company"},
                    f"buat {doctype}")["name"]


def prepare():
    today = datetime.now(JAKARTA).date()
    company = ensure_company(today)
    ensure_fiscal_year(today)
    ensure_uom()
    warehouse = ensure_warehouse()
    currency = company["default_currency"]
    ensure_price_list(BUYING, currency, True)
    ensure_price_list(SELLING, currency, False)
    ensure_item()
    ensure_item_price(BUYING, BUY_RATE)
    ensure_item_price(SELLING, SELL_RATE)
    fx = SimpleNamespace(
        company=COMPANY,
        currency=currency,
        warehouse=warehouse,
        supplier=ensure_party("Supplier", "supplier_name", SUPPLIER, "supplier_type"),
        customer=ensure_party("Customer", "customer_name", CUSTOMER, "customer_type"),
        receivable=company["default_receivable_account"],
        payable=company["default_payable_account"],
        cash=company["default_cash_account"],
        # Tanggal kebutuhan/kirim satu minggu ke depan: aman walau "hari ini" server sedikit beda.
        later=(today + timedelta(days=7)).isoformat(),
    )
    info(f"fixture: {vars(fx)}")
    return fx


# Skenario. Setiap pembangun menerima `Run` dan mengembalikan body POST.


def item_row(run, **fields):
    return {"item_code": ITEM, "uom": UOM, "conversion_factor": 1, "warehouse": run.fx.warehouse, **fields}


def buying_header(run):
    fx = run.fx
    return {"company": fx.company, "supplier": fx.supplier, "currency": fx.currency, "conversion_rate": 1,
            "buying_price_list": BUYING, "price_list_currency": fx.currency, "plc_conversion_rate": 1,
            "set_warehouse": fx.warehouse}


def selling_header(run):
    fx = run.fx
    return {"company": fx.company, "customer": fx.customer, "currency": fx.currency, "conversion_rate": 1,
            "selling_price_list": SELLING, "price_list_currency": fx.currency, "plc_conversion_rate": 1,
            "set_warehouse": fx.warehouse}


def purchase_order(run):
    later = run.fx.later
    return {**buying_header(run), "schedule_date": later, "remarks": run.remark("PO"), "items": [
        item_row(run, qty=10, rate=BUY_RATE, schedule_date=later),
        item_row(run, qty=5, rate=BUY_RATE_2, schedule_date=later),
    ]}


def receipt(run, label, lines):
    """Purchase Receipt untuk `(indeks baris PO, qty)`."""
    order = run.read("PO")
    items = []
    for index, qty in lines:
        line = order["items"][index]
        items.append(item_row(run, qty=qty, received_qty=qty, rate=line["rate"], purchase_order=order["name"],
                              purchase_order_item=line["name"]))
    return {**buying_header(run), "remarks": run.remark(label), "items": items}


def purchase_invoice(run):
    items = []
    for label in ("PR1", "PR2"):
        doc = run.read(label)
        for line in doc["items"]:
            items.append(item_row(run, qty=line["qty"], rate=line["rate"], purchase_order=line["purchase_order"],
                                  po_detail=line["purchase_order_item"], purchase_receipt=doc["name"],
                                  pr_detail=line["name"]))
    return {**buying_header(run), "credit_to": run.fx.payable, "remarks": run.remark("PI"), "items": items}


def payment(run, label, payment_type, invoice_label):
    fx = run.fx
    invoice = run.read(invoice_label)
    amount = invoice["outstanding_amount"]
    receive = payment_type == "Receive"
    return {
        "payment_type": payment_type,
        "company": fx.company,
        "party_type": "Customer" if receive else "Supplier",
        "party": fx.customer if receive else fx.supplier,
        "paid_from": fx.receivable if receive else fx.cash,
        "paid_to": fx.cash if receive else fx.payable,
        "paid_amount": amount,
        "received_amount": amount,
        "source_exchange_rate": 1,
        "target_exchange_rate": 1,
        "reference_no": f"flow-{run.side}-{TAG}-{label}",
        "remarks": run.remark(label),
        "references": [{"reference_doctype": invoice["doctype"], "reference_name": invoice["name"],
                        "allocated_amount": amount}],
    }


def sales_order(run):
    later = run.fx.later
    return {**selling_header(run), "order_type": "Sales", "delivery_date": later,
            "items": [item_row(run, qty=12, rate=SELL_RATE, delivery_date=later)]}


def delivery_note(run):
    order = run.read("SO")
    line = order["items"][0]
    return {**selling_header(run), "items": [
        item_row(run, qty=line["qty"], rate=line["rate"], against_sales_order=order["name"],
                 so_detail=line["name"]),
    ]}


def sales_invoice(run):
    note = run.read("DN")
    line = note["items"][0]
    return {**selling_header(run), "debit_to": run.fx.receivable, "remarks": run.remark("SI"), "items": [
        item_row(run, qty=line["qty"], rate=line["rate"], sales_order=line["against_sales_order"],
                 so_detail=line["so_detail"], delivery_note=note["name"], dn_detail=line["name"]),
    ]}


# (label, DocType, pembangun, harus sudah submit, dokumen sumber yang ikut berubah)
STEPS = [
    ("PO", "Purchase Order", purchase_order, [], []),
    ("PR1", "Purchase Receipt", lambda run: receipt(run, "PR1", [(0, 4)]), ["PO"], ["PO"]),
    ("PR2", "Purchase Receipt", lambda run: receipt(run, "PR2", [(0, 6), (1, 5)]), ["PO"], ["PO"]),
    ("PI", "Purchase Invoice", purchase_invoice, ["PO", "PR1", "PR2"], ["PO", "PR1", "PR2"]),
    ("PE-Pay", "Payment Entry", lambda run: payment(run, "PE-Pay", "Pay", "PI"), ["PI"], ["PI"]),
    ("SO", "Sales Order", sales_order, [], []),
    ("DN", "Delivery Note", delivery_note, ["SO", "PR1", "PR2"], ["SO"]),
    ("SI", "Sales Invoice", sales_invoice, ["SO", "DN"], ["SO", "DN"]),
    ("PE-Receive", "Payment Entry", lambda run: payment(run, "PE-Receive", "Receive", "SI"), ["SI"], ["SI"]),
]
SOURCES = {label: sources for label, _, _, _, sources in STEPS}
STEP_ORDER = [s[0] for s in STEPS] + ["batal " + s[0] for s in reversed(STEPS)]

# Field yang dibandingkan.
TOTALS = ["docstatus", "status", "currency", "conversion_rate", "total_qty", "total", "net_total", "base_net_total",
          "total_taxes_and_charges", "grand_total", "base_grand_total", "rounding_adjustment", "rounded_total",
          "base_rounded_total"]
HEADER = {
    "Purchase Order": TOTALS + ["supplier", "per_received", "per_billed", "advance_paid"],
    "Purchase Receipt": TOTALS + ["supplier", "per_billed", "per_returned"],
    "Purchase Invoice": TOTALS + ["supplier", "credit_to", "is_opening", "outstanding_amount"],
    "Sales Order": TOTALS + ["customer", "per_delivered", "per_billed", "delivery_status", "billing_status",
                             "advance_paid"],
    "Delivery Note": TOTALS + ["customer", "per_billed", "per_returned"],
    "Sales Invoice": TOTALS + ["customer", "debit_to", "is_opening", "outstanding_amount"],
    "Payment Entry": ["docstatus", "status", "payment_type", "party_type", "party", "paid_from", "paid_to",
                      "paid_from_account_currency", "paid_to_account_currency", "paid_amount", "received_amount",
                      "base_paid_amount", "base_received_amount", "source_exchange_rate", "target_exchange_rate",
                      "total_allocated_amount", "base_total_allocated_amount", "unallocated_amount",
                      "difference_amount"],
}
ITEM_COMMON = ["item_code", "qty", "stock_qty", "conversion_factor", "uom", "stock_uom", "price_list_rate", "rate",
               "amount", "net_amount", "base_net_amount", "warehouse", "cost_center"]
SCHEDULE = ["payment_term", "invoice_portion", "payment_amount", "outstanding", "paid_amount",
            "base_payment_amount", "base_outstanding", "base_paid_amount"]
TABLES = {
    "Purchase Order": {"items": ITEM_COMMON + ["received_qty", "billed_amt"], "payment_schedule": SCHEDULE},
    "Purchase Receipt": {"items": ITEM_COMMON + ["received_qty", "valuation_rate", "billed_amt", "purchase_order",
                                                 "purchase_order_item"]},
    "Purchase Invoice": {"items": ITEM_COMMON + ["expense_account", "purchase_order", "po_detail",
                                                 "purchase_receipt", "pr_detail"], "payment_schedule": SCHEDULE},
    "Sales Order": {"items": ITEM_COMMON + ["delivered_qty", "billed_amt"], "payment_schedule": SCHEDULE},
    "Delivery Note": {"items": ITEM_COMMON + ["incoming_rate", "expense_account", "billed_amt",
                                              "against_sales_order", "so_detail"]},
    "Sales Invoice": {"items": ITEM_COMMON + ["income_account", "sales_order", "so_detail", "delivery_note",
                                              "dn_detail"], "payment_schedule": SCHEDULE},
    "Payment Entry": {"references": ["reference_doctype", "reference_name", "total_amount", "outstanding_amount",
                                     "allocated_amount", "exchange_rate", "exchange_gain_loss"]},
}
BIN_FIELDS = ["actual_qty", "reserved_qty", "ordered_qty", "projected_qty"]
GL_FIELDS = ["account", "party_type", "party", "debit", "credit", "debit_in_account_currency",
             "credit_in_account_currency", "account_currency", "against", "against_voucher_type", "against_voucher",
             "voucher_type", "voucher_detail_no", "cost_center", "is_opening", "is_advance", "is_cancelled"]
SLE_FIELDS = ["item_code", "warehouse", "voucher_type", "voucher_detail_no", "actual_qty", "qty_after_transaction",
              "incoming_rate", "outgoing_rate", "valuation_rate", "stock_value", "stock_value_difference",
              "stock_queue", "is_cancelled"]
# Baris pembalik SLE saat batal tidak diproses ulang Python (saldo berjalan tidak dipakai siapa pun), jadi yang
# dibandingkan hanya identitas dan qty.
SLE_CANCEL_FIELDS = ["item_code", "warehouse", "voucher_type", "voucher_detail_no", "actual_qty", "is_cancelled"]
PLE_FIELDS = ["account_type", "account", "party_type", "party", "voucher_type", "voucher_detail_no",
              "against_voucher_type", "against_voucher_no", "amount", "amount_in_account_currency",
              "account_currency", "delinked"]
LEDGERS = [
    ("GL Entry", GL_FIELDS, GL_FIELDS,
     ["account", "party", "against_voucher", "is_cancelled", "debit", "credit", "voucher_detail_no"]),
    ("Stock Ledger Entry", SLE_FIELDS, SLE_CANCEL_FIELDS,
     ["warehouse", "item_code", "is_cancelled", "actual_qty", "voucher_detail_no"]),
    ("Payment Ledger Entry", PLE_FIELDS, PLE_FIELDS,
     ["account", "party", "against_voucher_no", "delinked", "amount", "voucher_detail_no"]),
]

# docs/HANDOVER.md; "Belum" di crates/erp_selling/src/sales_order.rs dan crates/erp_buying/src/purchase_order.rs.
BIN_REASON = "Rust belum mengisi reserved_qty/ordered_qty Bin dari Sales/Purchase Order"


def days(later, base):
    try:
        return (date.fromisoformat(str(later)[:10]) - date.fromisoformat(str(base)[:10])).days
    except ValueError:
        return None


def deep_round(value):
    if isinstance(value, list):
        return [deep_round(v) for v in value]
    if isinstance(value, (int, float)) and not isinstance(value, bool):
        return round(float(value), 6)
    return value


class Run:
    """Satu jalannya skenario lewat satu server. Nama dokumen dan baris anak diganti label (`PO`, `PO.items#1`)
    saat dibandingkan, karena nama di kedua jalan berbeda."""

    def __init__(self, side, base, fx, snapshot=True):
        self.side, self.base, self.fx = side, base, fx
        # `snapshot`: baca hasil tiap langkah untuk dibandingkan; putaran waktu tidak membutuhkannya.
        self.snapshot = snapshot
        self.names, self.doctypes, self.labels = {}, {}, {}
        self.submitted, self.cancelled = [], []
        self.errors, self.snapshots = {}, {}
        self.times = {}
        self.start_bin = self.end_bin = None

    def timed(self, label, operation, method, path, body):
        """`write` dengan waktunya dicatat per (langkah, operasi)."""
        start = time.perf_counter()
        data = self.write(method, path, body)
        self.times[(label, operation)] = time.perf_counter() - start
        return data

    def remark(self, label):
        return f"flow {self.side} {TAG} {label}"

    def write(self, method, path, body):
        s, p, h = call(self.base, method, path, body=body)
        if s not in (200, 202):
            raise FlowError(error_text(s, p))
        if self.base != PYTHON and by_python(h):
            raise FlowError(f"{method} {path} dilayani Python (gunicorn), bukan Rust")
        return (p.get("data") if isinstance(p, dict) else None) or {}

    def read(self, label):
        doc = py_doc(self.doctypes[label], self.names[label])
        if doc is None:
            raise FlowError(f"{label} {self.names[label]} tidak ditemukan Python")
        for table, rows in doc.items():
            if isinstance(rows, list):
                for row in rows:
                    if isinstance(row, dict) and row.get("name"):
                        self.labels[row["name"]] = f"{label}.{table}#{row.get('idx')}"
        return doc

    def submit(self, label, doctype, body):
        data = self.timed(label, "buat", "POST", f"/api/resource/{doctype}", body)
        name = data.get("name")
        if not name:
            raise FlowError(f"POST {doctype} tanpa name: {str(data)[:200]}")
        self.names[label], self.doctypes[label], self.labels[name] = name, doctype, label
        try:
            self.timed(label, "submit", "PUT", f"/api/resource/{doctype}/{name}", {"docstatus": 1})
        except FlowError as e:
            # Draft dibuang supaya tidak menahan pembatalan dokumen sumbernya.
            call(self.base, "DELETE", f"/api/resource/{doctype}/{name}")
            del self.names[label]
            raise FlowError(f"submit {name}: {e}")
        # Dicatat sebelum dibaca: bila Python gagal membacanya, dokumen tetap dibatalkan di akhir.
        self.submitted.append(label)
        if self.snapshot:
            info(f"{self.side} {label} = {name}")
        self.read(label)

    def cancel(self, label):
        path = f"/api/resource/{self.doctypes[label]}/{self.names[label]}"
        self.timed(label, "batal", "PUT", path, {"docstatus": 2})
        self.cancelled.append(label)

    def bin(self):
        rows = py_list("Bin", {"item_code": ITEM, "warehouse": self.fx.warehouse}, BIN_FIELDS, limit=1)
        return {f: round(float((rows[0] if rows else {}).get(f) or 0), 6) for f in BIN_FIELDS}

    def norm(self, value):
        if isinstance(value, bool):
            return float(value)
        if isinstance(value, (int, float)):
            return round(float(value), 6)
        if isinstance(value, str):
            value = value.strip()
            return self.labels.get(value, value)
        return value

    def state(self, label):
        """Field dokumen yang dibandingkan; tanggal jatuh tempo sebagai selisih hari dari tanggal dokumen."""
        doc = self.read(label)
        doctype = doc["doctype"]
        base = doc.get("posting_date") or doc.get("transaction_date")
        out = {f: self.norm(doc.get(f)) for f in HEADER[doctype]}
        if doctype in ("Purchase Invoice", "Sales Invoice"):
            out["due_date (hari)"] = days(doc.get("due_date"), base)
        for table, fields in TABLES[doctype].items():
            rows = []
            for row in sorted(doc.get(table) or [], key=lambda r: r.get("idx") or 0):
                values = {f: self.norm(row.get(f)) for f in fields}
                if table == "payment_schedule":
                    values["due_date (hari)"] = days(row.get("due_date"), base)
                rows.append(values)
            out[table] = rows
        return out

    def ledger_rows(self, label, cancelling):
        doctype, name = self.doctypes[label], self.names[label]
        out = {}
        for ledger, fields, cancel_fields, key in LEDGERS:
            fields = cancel_fields if cancelling else fields
            rows = [self.ledger_row(r, fields) for r in
                    py_list(ledger, {"voucher_type": doctype, "voucher_no": name}, fields)]
            rows.sort(key=lambda r: tuple((0, v) if isinstance(v, float) else (1, str(v or "")) for v in
                                          (r.get(k) for k in key if k in r)))
            out[ledger] = rows
        return out

    def ledger_row(self, row, fields):
        out = {}
        for f in fields:
            value = row.get(f)
            if f == "stock_queue" and value not in (None, ""):
                try:
                    value = json.dumps(deep_round(json.loads(value)))
                except (TypeError, ValueError):
                    pass
            elif f == "against" and value:
                value = ", ".join(sorted(self.norm(part) for part in str(value).split(",") if part.strip()))
            else:
                value = self.norm(value)
            out[f] = value
        return out

    def take(self, step, label):
        cancelling = step.startswith("batal ")
        try:
            docs = {l: self.state(l) for l in [label] + SOURCES[label] if l in self.names}
            self.snapshots[step] = {"bin": self.bin(), "docs": docs, "ledger": self.ledger_rows(label, cancelling)}
        except (FlowError, KeyError, TypeError, ValueError) as e:
            self.errors[step] = f"baca hasil: {type(e).__name__}: {e}"

    def scenario(self):
        print(f"\n== Jalan {self.side} ({self.base})")
        self.start_bin = self.bin()
        for label, doctype, build, needs, _ in STEPS:
            missing = [n for n in needs if n not in self.submitted]
            if missing:
                self.errors[label] = "dilewati karena " + ", ".join(missing) + " tidak ter-submit"
                continue
            try:
                self.submit(label, doctype, build(self))
            except (FlowError, KeyError, IndexError, TypeError, ValueError) as e:
                # KeyError dkk.: dokumen sumber yang dibaca Python tidak berisi field yang dibutuhkan pembangun.
                self.errors[label] = str(e) if isinstance(e, FlowError) else f"{type(e).__name__}: {e}"
                print(f"      {self.side} {label} gagal: {self.errors[label]}")
                continue
            if self.snapshot:
                self.take(label, label)
        for label, *_ in reversed(STEPS):
            if label not in self.submitted:
                continue
            step = "batal " + label
            try:
                self.cancel(label)
            except FlowError as e:
                self.errors[step] = str(e)
                print(f"      {self.side} {step} gagal: {e}")
                continue
            if self.snapshot:
                self.take(step, label)
        self.end_bin = self.bin()


# Perbandingan.

MISSING = object()


def same(a, b):
    if isinstance(a, float) and isinstance(b, float):
        return abs(a - b) <= TOL
    return a == b


def show(row):
    if not isinstance(row, dict):
        return repr(row)
    return ", ".join(f"{k}={v}" for k, v in row.items() if v not in (None, "", 0.0, "[]"))


def diff_tree(py, rs, path):
    """Beda antara nilai Python dan Rust sebagai daftar `(path, pesan)`."""
    out = []
    if isinstance(py, dict) and isinstance(rs, dict):
        for key in list(py) + [k for k in rs if k not in py]:
            out += diff_tree(py.get(key, MISSING), rs.get(key, MISSING), f"{path}.{key}" if path else str(key))
    elif isinstance(py, list) and isinstance(rs, list):
        if len(py) == len(rs):
            for i, (a, b) in enumerate(zip(py, rs), 1):
                out += diff_tree(a, b, f"{path}#{i}")
        else:
            lines = [f"{path}: Python {len(py)} baris, Rust {len(rs)} baris"]
            lines += [f"  Python {show(r)}" for r in py] + [f"  Rust   {show(r)}" for r in rs]
            out.append((path, "\n      ".join(lines)))
    elif py is MISSING:
        out.append((path, f"{path}: hanya Rust = {rs!r}"))
    elif rs is MISSING:
        out.append((path, f"{path}: hanya Python = {py!r}"))
    elif not same(py, rs):
        if (py is None and rs in ("", 0.0)) or (rs is None and py in ("", 0.0)):
            # Beda yang diketahui (docs/HANDOVER.md): Rust membaca teks kosong sebagai null.
            generic = re.sub(r"#\d+", "", path)
            notes.add(f"{generic}: Python {py!r}, Rust {rs!r}")
        else:
            out.append((path, f"{path}: Python {py!r} != Rust {rs!r}"))
    return out


def report(name, diffs):
    """`diffs`: `(pesan, alasan)`; alasan terisi berarti beda yang diketahui."""
    unknown = [m for m, why in diffs if not why]
    ok = check(name, not unknown, "\n      ".join(unknown))
    for message, why in diffs:
        if why:
            print(f"      diketahui: {message} ({why})")
            known_hits.append(f"{name}: {message}")
    return ok


def bin_diffs(py_delta, rs_delta):
    out = []
    for f in BIN_FIELDS:
        a, b = py_delta[f], rs_delta[f]
        if abs(a - b) <= TOL:
            continue
        why = None
        if f in ("reserved_qty", "ordered_qty") and abs(b) <= TOL:
            why = BIN_REASON
        elif f == "projected_qty":
            explained = ((py_delta["ordered_qty"] - rs_delta["ordered_qty"])
                         - (py_delta["reserved_qty"] - rs_delta["reserved_qty"]))
            if abs((a - b) - explained) <= TOL:
                why = BIN_REASON + ", projected_qty ikut"
        out.append((f"Bin.{f} berubah: Python {a:+g}, Rust {b:+g}", why))
    return out


def delta(after, before):
    return {f: round(after[f] - before[f], 6) for f in BIN_FIELDS}


def compare(runs):
    print("\n== Perbandingan per langkah (Python vs Rust)")
    previous = {r.side: r.start_bin for r in runs}
    for step in STEP_ORDER:
        snaps = {r.side: r.snapshots.get(step) for r in runs}
        errors = {r.side: r.errors.get(step) for r in runs}
        if not any(snaps.values()) and not any(errors.values()):
            continue
        if not all(snaps.values()):
            label = step.removeprefix("batal ")
            outcome = {side: errors[side] or ("berhasil" if snaps[side] else f"tidak dijalankan, {label} belum "
                                              "ter-submit") for side in snaps}
            check(f"{step}: berhasil di Python dan Rust", False, " | ".join(f"{s}: {o}" for s, o in outcome.items()))
        else:
            py, rs = snaps["Python"], snaps["Rust"]
            report(f"{step}: dokumen", [(m, None) for _, m in diff_tree(py["docs"], rs["docs"], "")])
            report(f"{step}: Bin {ITEM}", bin_diffs(delta(py["bin"], previous["Python"]),
                                                    delta(rs["bin"], previous["Rust"])))
            label = step.removeprefix("batal ")
            for ledger, *_ in LEDGERS:
                diffs = diff_tree(py["ledger"][ledger], rs["ledger"][ledger], f"{label} {ledger}")
                report(f"{step}: {ledger}", [(m, None) for _, m in diffs])
        for side, snap in snaps.items():
            if snap:
                previous[side] = snap["bin"]


def check_cancelled(run):
    """Setelah semua dibatalkan: ledger tiap voucher bersih nol, semua baris ditandai batal, status Cancelled."""
    print(f"\n== Setelah batal, {run.side}")
    for label in run.submitted:
        doctype, name = run.doctypes[label], run.names[label]
        if label not in run.cancelled:
            check(f"{run.side}: {label} dibatalkan", False, run.errors.get("batal " + label, ""))
            continue
        problems = []
        try:
            voucher = {"voucher_type": doctype, "voucher_no": name}
            sums = defaultdict(float)
            for r in py_list("GL Entry", voucher, ["account", "debit", "credit", "is_cancelled"]):
                sums["GL " + r["account"]] += float(r["debit"] or 0) - float(r["credit"] or 0)
                if not r["is_cancelled"]:
                    problems.append(f"GL {r['account']} belum is_cancelled")
            for r in py_list("Stock Ledger Entry", voucher, ["item_code", "warehouse", "actual_qty", "is_cancelled"]):
                sums[f"SLE {r['item_code']} {r['warehouse']}"] += float(r["actual_qty"] or 0)
                if not r["is_cancelled"]:
                    problems.append(f"SLE {r['warehouse']} belum is_cancelled")
            fields = ["account", "party", "against_voucher_no", "amount", "delinked"]
            for r in py_list("Payment Ledger Entry", voucher, fields):
                against = run.labels.get(r["against_voucher_no"], r["against_voucher_no"])
                sums[f"PLE {r['account']} {r['party']} {against}"] += float(r["amount"] or 0)
                if not r["delinked"]:
                    problems.append(f"PLE {r['account']} belum delinked")
            problems += [f"{k} bersih {v:+g}" for k, v in sums.items() if abs(v) > TOL]
            doc = py_doc(doctype, name) or {}
            if doc.get("docstatus") != 2 or doc.get("status") != "Cancelled":
                problems.append(f"docstatus {doc.get('docstatus')} status {doc.get('status')!r}")
        except FlowError as e:
            problems.append(str(e))
        check(f"{run.side}: {label} setelah batal: ledger bersih nol, status Cancelled", not problems,
              "; ".join(problems))
    check(f"{run.side}: Bin {ITEM} kembali seperti sebelum jalan", same_bin(run.end_bin, run.start_bin),
          f"awal {run.start_bin}, akhir {run.end_bin}")


def same_bin(a, b):
    return all(abs(a[f] - b[f]) <= TOL for f in BIN_FIELDS)


# Waktu.


def timing_rounds(fx, count):
    """`count` putaran per sisi. Urutan sisi bergantian supaya pertumbuhan database tidak selalu membebani sisi yang
    sama. Hasilnya `{sisi: {(langkah, operasi): [detik]}}`."""
    samples = {"Python": defaultdict(list), "Rust": defaultdict(list)}
    for number in range(1, count + 1):
        sides = [("Python", PYTHON), ("Rust", RUST)]
        for side, base in sides if number % 2 else reversed(sides):
            run = Run(side, base, fx, snapshot=False)
            try:
                run.scenario()
            except FlowError as e:
                check(f"putaran waktu {number} {side}: baca Bin {ITEM}", False, str(e))
                continue
            clean = not run.errors and same_bin(run.end_bin, run.start_bin)
            check(f"putaran waktu {number} {side}: semua langkah berhasil, Bin kembali", clean,
                  f"{run.errors or ''} Bin awal {run.start_bin}, akhir {run.end_bin}")
            for key, seconds in run.times.items():
                samples[side][key].append(seconds)
    return samples


def timing_table(samples, title):
    """Median tiap operasi dalam milidetik. Total hanya menjumlahkan operasi yang diukur di kedua sisi."""
    print(f"\n== Waktu per langkah, ms ({title})")
    print(f"{'langkah':<12}{'operasi':<9}{'Python':>9}{'Rust':>9}{'Python/Rust':>13}")

    def line(label, operation, py, rs):
        cells = ["-" if v is None else f"{v:.1f}" for v in (py, rs)]
        ratio = f"{py / rs:.1f}x" if py is not None and rs else "-"
        print(f"{label:<12}{operation:<9}{cells[0]:>9}{cells[1]:>9}{ratio:>13}")

    totals = [0.0, 0.0]
    for label, *_ in STEPS:
        for operation in ("buat", "submit", "batal"):
            values = [samples.get(side, {}).get((label, operation)) for side in ("Python", "Rust")]
            if not any(values):
                continue
            py, rs = (statistics.median(v) * 1000 if v else None for v in values)
            line(label, operation, py, rs)
            if py is not None and rs is not None:
                totals[0] += py
                totals[1] += rs
    line("total", "", *totals)


def main(keys_path):
    global TOKEN
    with open(keys_path) as f:
        keys = json.load(f)
    TOKEN = f"token {keys['api_key']}:{keys['api_secret']}"
    s, p, _ = call(PYTHON, "GET", "/api/method/frappe.auth.get_logged_user")
    if not check("token API ke Python", s == 200 and isinstance(p, dict) and p.get("message") == "Administrator",
                 error_text(s, p)):
        sys.exit(1)
    try:
        fx = prepare()
    except FlowError as e:
        check("fixture lewat Python", False, str(e))
        sys.exit(1)
    # Python dulu sampai semua dibatalkan, lalu Rust: stok item kembali ke keadaan awal sebelum jalan Rust,
    # jadi saldo berjalan SLE dan valuasi FIFO kedua jalan bisa dibandingkan langsung.
    runs = [Run("Python", PYTHON, fx), Run("Rust", RUST, fx)]
    for run in runs:
        try:
            run.scenario()
        except FlowError as e:
            check(f"{run.side}: baca Bin {ITEM}", False, str(e))
            sys.exit(1)
    compare(runs)
    for run in runs:
        check_cancelled(run)
    if TIMING_ROUNDS:
        samples = timing_rounds(fx, TIMING_ROUNDS)
        title = f"median {TIMING_ROUNDS} putaran sesudah jalan perbandingan sebagai pemanasan"
    else:
        samples = {run.side: {key: [seconds] for key, seconds in run.times.items()} for run in runs}
        title = "jalan perbandingan saja, tanpa pemanasan"
    timing_table(samples, title)
    print()
    for note in sorted(notes):
        print("catatan " + note)
    if known_hits:
        print(f"{len(known_hits)} beda diketahui (lihat 'diketahui' di atas)")
    print(f"{len(failures)} gagal" if failures else "Semua lulus")
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main(sys.argv[1])
