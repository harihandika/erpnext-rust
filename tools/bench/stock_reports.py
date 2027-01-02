"""Uji banding laporan langsung pada satu site bench sekali pakai, dari folder sites.

    ../env/bin/python stock_reports.py <site> <keys.json> <binary contoh stock_reports>

Memakai LOAD_PSQL dan LOAD_HISTORY dari load.py. Kedua sisi membaca item yang sama sebelum dan sesudah
penambahan riwayat item lain, lalu laporan yang riwayat itu LOLOS filternya: sebagai saldo awal, sebagai baris
hasil satu hari, dan tanpa filter item. Waktu mencakup transaksi baca, tanpa HTTP dan pembuatan koneksi.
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

SAMPLES = 5
# Dengan riwayat di atas 100.000 entri satu laporan bisa belasan detik; pengukuran dikurangi supaya job tetap muat.
LONG_SAMPLES = SAMPLES if load.HISTORY <= 100_000 else 3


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


def peak_memory():
    """Memori puncak (MiB) proses anak terbesar sejauh ini, yaitu contoh Rust. Hanya ada di Unix."""
    import resource

    return resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss / 1024


def compare(site, binary, filters, label, counts, samples=SAMPLES):
    """Jalankan laporan di `counts` (nama: jumlah baris, None bila bebas) di kedua sisi; isinya harus sama persis."""
    from frappe.desk.query_report import run

    raw = subprocess.check_output([binary, site, str(samples), *counts], input=json.dumps(filters), text=True)
    rust = json.loads(raw, parse_float=Decimal)
    observed = {}
    for name, count in counts.items():
        times = rust[name]["ms"]
        if len(times) != samples + 1:
            raise flow.FlowError(f"{name}: perlu satu pemanasan dan {samples} pengukuran")
        # Contoh Rust sudah memastikan isi laporannya sama di semua pengukuran.
        rs = rows(name, rust[name]["result"])
        py_ms = []
        for _ in times:
            start = time.perf_counter()
            report = run(name, filters=json.dumps(filters), ignore_prepared_report=True)
            frappe.db.rollback()
            py_ms.append((time.perf_counter() - start) * 1000)
            py = rows(name, report["result"], report["columns"])
            if count not in (None, len(py)) or py != rs:
                first = next(((a, b) for a, b in zip(py, rs) if a != b), None)
                raise flow.FlowError(f"{name} ({label}): harap {count} baris, Python {len(py)}, Rust {len(rs)}; "
                                     f"beda pertama (Python, Rust): {first}")
            if name == "Stock Ledger" and py[0][0][0] != "'Opening'":
                raise flow.FlowError(f"{name}: baris pertama seharusnya saldo awal, hasil: {py[0]}")
        observed[name] = rs
        # Pengukuran pertama untuk pemanasan.
        print(f"ok    {name} ({label}), {len(rs)} baris sama; median {samples} kali: "
              f"Python {statistics.median(py_ms[1:]):.2f} ms, Rust {statistics.median(times[1:]):.2f} ms; "
              f"puncak memori Rust sejauh ini {peak_memory():.0f} MiB", flush=True)
    return observed


def check_balance(observed, item, opening, received):
    """Saldo satu item tanpa pengeluaran: saldo awal, masuk, dan akhir (semua ber-rate sama) menurut data uji."""
    def both(qty):
        return qty, qty * load.OPENING_RATE

    problems = []
    balance = next((v for k, v in observed["Stock Balance"] if k[0] == item), None)
    expected = {"opening": both(opening), "in": both(received), "out": both(0), "bal": both(opening + received)}
    found = balance and {k: (balance[f"{k}_qty"], balance[f"{k}_val"]) for k in expected}
    if found != expected:
        problems.append(f"Stock Balance {found}, seharusnya {expected}")
    if "Stock Ledger" in observed:
        ledger = [(v["qty_after_transaction"], v["stock_value"]) for _, v in observed["Stock Ledger"]]
        if (ledger[0], ledger[-1]) != (both(opening), both(opening + received)):
            problems.append(f"Stock Ledger {ledger[0]} sampai {ledger[-1]}, seharusnya "
                            f"{both(opening)} sampai {both(opening + received)}")
    if problems:
        raise flow.FlowError(f"{item}: " + "; ".join(problems))


def compare_long_history(site, binary, filters, item):
    """Riwayat `item` lolos filter. Entri stok awal item adalah entri terakhirnya; sisanya masing-masing 1 unit."""
    days = dict(frappe.db.sql("""select posting_date, count(*) from `tabStock Ledger Entry`
        where item_code = %s and is_cancelled = 0 group by posting_date""", item))
    total, last = sum(days.values()), max(days)
    tomorrow = (last + timedelta(days=1)).isoformat()
    selected = {**filters, "item_code": [item]}

    def received(day):
        return days[day] + (load.OPENING_QTY - 1 if day == last else 0)

    def before(day):
        return sum(n for d, n in days.items() if d < day)

    observed = compare(site, binary, {**selected, "from_date": tomorrow, "to_date": tomorrow},
                       f"saldo awal dari {total} entri", {"Stock Balance": 2, "Stock Ledger": 1}, LONG_SAMPLES)
    check_balance(observed, item, total - 1 + load.OPENING_QTY, 0)

    # Satu hari memuat paling banyak 86.400 entri riwayat (satu per detik), jadi ukuran hasil tetap terbatas.
    day = max(days, key=days.get)
    period = {"from_date": day.isoformat(), "to_date": day.isoformat()}
    observed = compare(site, binary, {**selected, **period},
                       f"{days[day]} entri dalam periode, {before(day)} sebelumnya",
                       {"Stock Balance": 2, "Stock Ledger": days[day] + 1}, LONG_SAMPLES)
    check_balance(observed, item, before(day), received(day))

    period = {"from_date": last.isoformat(), "to_date": last.isoformat()}
    everything = {k: v for k, v in filters.items() if k not in ("item_code", "warehouse")}
    entries = frappe.db.count("Stock Ledger Entry", {
        "company": filters["company"], "is_cancelled": 0, "posting_date": ("<=", last)})
    observed = compare(site, binary, {**everything, **period},
                       f"tanpa filter item dan gudang, {entries} entri", {"Stock Balance": None}, LONG_SAMPLES)
    check_balance(observed, item, before(last), received(last))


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
        counts = {"Stock Balance": 2, "Stock Ledger": 3}
        before = compare(site, binary, filters, "mutasi, tambahan 0 entri item lain", counts)
        load.seed_history(other, fx.warehouse, receipt, load.HISTORY)
        n = frappe.db.count("Stock Ledger Entry", {"item_code": other, "is_cancelled": 0}) - 1
        if n != load.HISTORY or n <= 0:
            raise flow.FlowError(f"riwayat tambahan: {n}, seharusnya {load.HISTORY}")
        if compare(site, binary, filters, f"mutasi, tambahan {n} entri item lain", counts) != before:
            raise flow.FlowError("riwayat item lain mengubah hasil laporan")
        # Sehari setelah mutasi terakhir, seluruh stok harus muncul sebagai saldo awal.
        tomorrow = (date.fromisoformat(max(dates)) + timedelta(days=1)).isoformat()
        observed = compare(site, binary, {**filters, "from_date": tomorrow, "to_date": tomorrow},
                           f"saldo awal, tambahan {n} entri item lain", {"Stock Balance": 2, "Stock Ledger": 1})
        check_balance(observed, item, load.OPENING_QTY - 1, 0)
        compare_long_history(site, binary, filters, other)
    finally:
        frappe.destroy()


if __name__ == "__main__":
    main(*sys.argv[1:])
