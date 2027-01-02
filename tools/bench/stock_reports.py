"""Uji banding laporan langsung pada satu site bench sekali pakai, dari folder sites.

    ../env/bin/python stock_reports.py <site> <keys.json> <binary contoh stock_reports>

Memakai LOAD_PSQL dan LOAD_HISTORY dari load.py. Kedua sisi membaca item yang sama sebelum dan sesudah
penambahan riwayat item lain. Waktu mencakup transaksi baca, tanpa HTTP dan pembuatan koneksi.
"""

import json
import statistics
import subprocess
import sys
import time
from datetime import date, timedelta
from decimal import Decimal

import frappe

import flow
import load


def rows(name, result, columns=()):
    """Samakan bentuk baris Total Frappe (daftar, nol bisa kosong) dan angka desimal Rust (teks)."""
    out = []
    for row in result:
        if isinstance(row, list):
            row = dict(zip((c["fieldname"] for c in columns), row, strict=True))
        if name == "Stock Balance":
            fields = ["opening_qty", "opening_val", "in_qty", "in_val", "out_qty", "out_val",
                      "bal_qty", "bal_val", "val_rate", "reserved_stock"]
        else:
            fields = ["qty_after_transaction", "stock_value", "valuation_rate"]
            if row["item_code"] != "'Opening'":
                fields += ["actual_qty", "in_qty", "out_qty", "stock_value_difference", "incoming_rate"]
                if "in_out_rate" in row:
                    fields.append("in_out_rate")
        key = (row["item_code"], row.get("warehouse") or "", row.get("voucher_no") or "",
               row.get("stock_ledger_entry") or "")
        values = {f: Decimal(0 if key[0] == "Total" and row[f] == "" else str(row[f])) for f in fields}
        out.append((key, values))
    return out


def compare(site, binary, filters, history, opening_only=False):
    from frappe.desk.query_report import run

    raw = subprocess.check_output([binary, site], input=json.dumps(filters), text=True)
    rust = json.loads(raw, parse_float=Decimal)
    observed = {}
    for name, count in [("Stock Balance", 2), ("Stock Ledger", 1 if opening_only else 3)]:
        py_ms, rs_ms = [], []
        if len(rust[name]) != 6:
            raise flow.FlowError(f"{name}: perlu satu pemanasan dan lima pengukuran")
        for i, (ms, result) in enumerate(rust[name]):
            start = time.perf_counter()
            report = run(name, filters=json.dumps(filters), ignore_prepared_report=True)
            frappe.db.rollback()
            elapsed = (time.perf_counter() - start) * 1000
            py = rows(name, report["result"], report["columns"])
            rs = rows(name, result)
            if len(py) != count or py != rs:
                raise flow.FlowError(f"{name}: harap {count} baris, Python {py}, Rust {rs}")
            if name == "Stock Ledger" and py[0][0][0] != "'Opening'":
                raise flow.FlowError(f"{name}: baris pertama seharusnya saldo awal, hasil: {py[0]}")
            if observed.setdefault(name, py) != py:
                raise flow.FlowError(f"{name}: isi laporan berubah antar-pengukuran")
            if i:  # pengukuran pertama untuk pemanasan
                py_ms.append(elapsed)
                rs_ms.append(ms)
        period = "saldo awal" if opening_only else "mutasi"
        print(f"ok    {name} ({period}), tambahan {history} entri item lain, {count} baris sama; "
              f"median {len(rs_ms)} kali: Python {statistics.median(py_ms):.2f} ms, "
              f"Rust {statistics.median(rs_ms):.2f} ms")
    if opening_only:
        balance = observed["Stock Balance"][0][1]
        ledger = observed["Stock Ledger"][0][1]
        qty = load.OPENING_QTY - 1
        expected = (qty, qty * load.OPENING_RATE)
        if (any(balance[f] for f in ("in_qty", "out_qty", "in_val", "out_val"))
                or (balance["opening_qty"], balance["opening_val"]) != expected
                or (balance["bal_qty"], balance["bal_val"]) != expected
                or (ledger["qty_after_transaction"], ledger["stock_value"]) != expected):
            raise flow.FlowError(f"saldo awal seharusnya {expected} tanpa mutasi, hasil: {observed}")
    return observed


def main(site, keys_path, binary):
    with open(keys_path) as f:
        keys = json.load(f)
    flow.TOKEN = f"token {keys['api_key']}:{keys['api_secret']}"
    fx = flow.prepare()
    stock = load.Stock(fx)
    issue = stock.prepare().template
    item = issue["items"][0]["item_code"]
    doc = flow.py_write("POST", "/api/resource/Stock Entry", issue, "buat pengeluaran")
    flow.py_write("PUT", f"/api/resource/Stock Entry/{doc['name']}", {"docstatus": 1}, "submit pengeluaran")
    dates = [r["posting_date"] for r in flow.py_list("Stock Ledger Entry", {"item_code": item}, ["posting_date"])]
    filters = {"company": fx.company, "warehouse": [fx.warehouse], "item_code": [item],
               "from_date": min(dates), "to_date": max(dates), "valuation_field_type": "Currency"}
    other = stock.prepare().template["items"][0]["item_code"]
    receipt = flow.py_list("Stock Ledger Entry", {"item_code": other}, ["voucher_no"])[0]["voucher_no"]

    frappe.init(site, sites_path=".")
    frappe.connect()
    try:
        before = compare(site, binary, filters, 0)
        load.seed_history(other, fx.warehouse, receipt, load.HISTORY)
        n = frappe.db.count("Stock Ledger Entry", {"item_code": other, "is_cancelled": 0}) - 1
        if n != load.HISTORY or n <= 0:
            raise flow.FlowError(f"riwayat tambahan: {n}, seharusnya {load.HISTORY}")
        if compare(site, binary, filters, n) != before:
            raise flow.FlowError("riwayat item lain mengubah hasil laporan")
        # Sehari setelah mutasi terakhir, seluruh stok harus muncul sebagai saldo awal.
        tomorrow = (date.fromisoformat(max(dates)) + timedelta(days=1)).isoformat()
        compare(site, binary, {**filters, "from_date": tomorrow, "to_date": tomorrow}, n, opening_only=True)
    finally:
        frappe.destroy()


if __name__ == "__main__":
    main(*sys.argv[1:])
