"""Uji beban erpnext-server (Rust, :8001) dan ERPNext Python (:8000) di bench yang sama (GRAND-PLAN fase 0 butir 4).

Tiap pengguna virtual mengulang satu siklus:

    POST dokumen (draf) -> PUT docstatus 1 (submit) -> GET dokumennya -> GET daftar 20 dokumen terbaru

Skenario:
- `journal`: Journal Entry. Menulis GL Entry tanpa mengunci baris bersama; yang diperebutkan hanya nomor seri.
- `stock`: Stock Entry Material Issue 1 unit dari SATU item di satu gudang, seperti banyak petugas gudang mengeluarkan
  barang yang sama: semua submit berebut baris Bin dan riwayat Stock Ledger. Tiap jalan memakai item baru dengan stok
  awal, lalu diperiksa (dibaca lewat Python): jumlah entri sama dengan submit yang berhasil, saldo Bin sama dengan
  jumlah Stock Ledger, saldo berjalan tidak ganda atau bolong, nilai stok cocok, dan GL seimbang. Pelanggaran
  menggagalkan skrip.
- `stock-history`: seperti `stock`, tetapi item sudah punya LOAD_HISTORY entri Stock Ledger (disisipkan lewat SQL,
  konsisten dengan Bin). Bandingkan p50 submit-nya dengan `stock` pada 1 pengguna: biaya posting tidak boleh tumbuh
  bersama riwayat.

Tiap sisi dijalankan bergantian pada tiap tingkat konkurensi, dengan jeda pemanasan, sebanyak LOAD_ROUNDS putaran
(urutan sisi bergantian); ringkasan memakai median. Dicetak juga persentil latensi, error, CPU dan memori proses
server (`gunicorn`, `erpnext-server`, `postgres`) dari `ps`, dan p50 submit di sepertiga awal lawan sepertiga akhir
jalan (naik bila biaya submit tumbuh bersama riwayat).

    python load.py <keys.json>

Variabel lingkungan: FLOW_PYTHON_URL, FLOW_RUST_URL (seperti flow.py), LOAD_SCENARIOS (bawaan "journal,stock"),
LOAD_LEVELS (bawaan "4,16"), LOAD_ROUNDS (bawaan 3), LOAD_SECONDS (bawaan 20), LOAD_WARMUP (bawaan 3),
LOAD_HISTORY (bawaan 10000) dan LOAD_PSQL (perintah psql ke database site; wajib untuk `stock-history`). Klien Python
memakai satu thread per pengguna dan ikut memakai CPU mesin yang sama; angkanya untuk membandingkan kedua sisi, bukan
batas atas server. Hanya pustaka standar.
"""

import itertools
import json
import os
import shlex
import statistics
import subprocess
import sys
import threading
import time
from collections import defaultdict
from datetime import datetime

import flow

SCENARIOS = [v.strip() for v in os.environ.get("LOAD_SCENARIOS", "journal,stock").split(",") if v.strip()]
LEVELS = [int(v) for v in os.environ.get("LOAD_LEVELS", "4,16").split(",") if v.strip()]
ROUNDS = int(os.environ.get("LOAD_ROUNDS", "3"))
SECONDS = float(os.environ.get("LOAD_SECONDS", "20"))
WARMUP = float(os.environ.get("LOAD_WARMUP", "3"))
GROUPS = {"server": "gunicorn", "rust": "erpnext-server", "postgres": "postgres"}
KINDS = ["buat", "submit", "baca", "daftar"]
OPENING_QTY, OPENING_RATE = 100000, 1000
ITEM_NUMBERS = itertools.count(1)
HISTORY = int(os.environ.get("LOAD_HISTORY", "10000"))
PSQL = os.environ.get("LOAD_PSQL", "")

# Riwayat panjang: `:n` penerimaan 1 unit ber-rate sama, sedetik sekali sebelum stok awal, disalin dari entri stok
# awal. Entri stok awal dan Bin ikut disesuaikan supaya saldo berjalan, antrean FIFO, dan nilai tetap konsisten.
# Tanpa GL: cek GL hanya melihat voucher pengeluaran.
SEED_SQL = """
insert into "tabStock Ledger Entry"
select r.* from "tabStock Ledger Entry" t
cross join generate_series(1, :n) as g
cross join lateral (select t.posting_datetime - (:n - g + 1) * interval '1 second' as moment) w
cross join lateral jsonb_populate_record(t, jsonb_build_object(
    'name', t.name || '-' || g, 'creation', t.creation - (:n - g + 1) * interval '1 second',
    'posting_datetime', w.moment, 'posting_date', w.moment::date, 'posting_time', w.moment::time,
    'voucher_no', 'HIST-' || t.name || '-' || g, 'voucher_detail_no', t.name || '-' || g,
    'actual_qty', 1, 'qty_after_transaction', g, 'incoming_rate', :rate, 'valuation_rate', :rate,
    'stock_value', g * :rate, 'stock_value_difference', :rate, 'stock_queue', format('[[%s.0, %s.0]]', g, :rate)
)) r
where t.item_code = :'item' and t.is_cancelled = 0;
update "tabStock Ledger Entry" set qty_after_transaction = actual_qty + :n, stock_value = (actual_qty + :n) * :rate,
    stock_queue = format('[[%s.0, %s.0]]', (actual_qty + :n)::bigint, :rate)
where item_code = :'item' and voucher_no = :'voucher';
update "tabBin" set actual_qty = actual_qty + :n, stock_value = (actual_qty + :n) * :rate,
    projected_qty = projected_qty + :n
where item_code = :'item' and warehouse = :'warehouse';
analyze "tabStock Ledger Entry";
"""


def seed_history(item, warehouse, voucher, count):
    if not PSQL:
        raise flow.FlowError("LOAD_PSQL kosong: riwayat panjang tidak bisa disisipkan")
    command = shlex.split(PSQL) + ["-q", "-1", "-f", "-", "-v", "ON_ERROR_STOP=1"]
    for name, value in {"item": item, "warehouse": warehouse, "voucher": voucher,
                        "n": count, "rate": OPENING_RATE}.items():
        command += ["-v", f"{name}={value}"]
    done = subprocess.run(command, input=SEED_SQL, capture_output=True, text=True)
    if done.returncode != 0:
        raise flow.FlowError(f"sisipkan riwayat: {done.stderr.strip()[:500]}")


def processes(pattern):
    """`(pid, rss KiB, detik CPU kumulatif)` proses yang baris perintahnya memuat `pattern`."""
    try:
        out = subprocess.run(["ps", "-eo", "pid=,rss=,times=,args="], capture_output=True, text=True).stdout
    except OSError:  # tanpa procps (mis. Windows): kolom proses kosong
        return []
    rows = []
    for line in out.splitlines():
        parts = line.split(None, 3)
        if len(parts) == 4 and pattern in parts[3] and "load.py" not in parts[3] and "ps -eo" not in parts[3]:
            rows.append((int(parts[0]), int(parts[1]), float(parts[2])))
    return rows


class Monitor:
    """Memori puncak dan CPU yang terpakai oleh proses sebuah kelompok selama satu jalan."""

    def __init__(self, pattern):
        self.pattern, self.peak_rss, self.cpu0, self.stop = pattern, 0, {}, threading.Event()
        self.cpu1, self.thread, self.count = {}, threading.Thread(target=self.run, daemon=True), 0

    def sample(self):
        rows = processes(self.pattern)
        self.peak_rss = max(self.peak_rss, sum(r[1] for r in rows))
        self.count = max(self.count, len(rows))
        return {pid: cpu for pid, _, cpu in rows}

    def run(self):
        while not self.stop.wait(0.5):
            self.cpu1 = self.sample() or self.cpu1

    def start(self):
        self.cpu0 = self.sample()
        self.thread.start()

    def finish(self):
        self.stop.set()
        self.thread.join()
        self.cpu1 = self.sample() or self.cpu1
        spent = sum(max(cpu - self.cpu0.get(pid, 0.0), 0.0) for pid, cpu in self.cpu1.items())
        return {"cpu_s": spent, "rss_mib": self.peak_rss / 1024, "procs": self.count}


def machine_cpu():
    """Detik CPU terpakai seluruh mesin (user+system+irq, tanpa idle dan iowait) dari /proc/stat; None tanpa /proc."""
    try:
        with open("/proc/stat") as f:
            values = [int(v) for v in f.readline().split()[1:]]
    except (OSError, ValueError):
        return None
    busy = sum(values) - values[3] - (values[4] if len(values) > 4 else 0)
    return busy / os.sysconf("SC_CLK_TCK")


def percentile(sorted_values, q):
    if not sorted_values:
        return None
    return sorted_values[min(len(sorted_values) - 1, int(q * len(sorted_values)))]


# Skenario: `prepare()` menyiapkan data satu jalan dan mengembalikan `Case`.


class Case:
    def __init__(self, doctype, template, fields, verify=None):
        self.doctype, self.template, self.fields, self.verify = doctype, template, fields, verify


class Journal:
    def __init__(self, fx):
        company = flow.py_doc("Company", fx.company)
        row = {"cost_center": company.get("cost_center")}
        today = datetime.now(flow.JAKARTA).date().isoformat()
        self.template = {
            "voucher_type": "Journal Entry", "company": fx.company, "posting_date": today,
            "user_remark": f"load {flow.TAG}",
            "accounts": [{"account": fx.cash, "debit_in_account_currency": 1000, **row},
                         {"account": company.get("default_income_account"), "credit_in_account_currency": 1000, **row}],
        }

    def prepare(self):
        return Case("Journal Entry", self.template, ["name", "posting_date", "total_debit"])


class Stock:
    history = 0

    def __init__(self, fx):
        self.fx = fx
        self.group = flow.py_doc("Item", flow.ITEM)["item_group"]

    def entry(self, purpose, item, qty, **row):
        line = {"item_code": item, "qty": qty, "uom": flow.UOM, "stock_uom": flow.UOM, "conversion_factor": 1, **row}
        return {"stock_entry_type": purpose, "purpose": purpose, "company": self.fx.company, "items": [line]}

    def prepare(self):
        item = f"LOAD-{flow.TAG}-{next(ITEM_NUMBERS)}"
        flow.py_write("POST", "/api/resource/Item", {
            "item_code": item, "item_name": item, "item_group": self.group, "stock_uom": flow.UOM,
            "is_stock_item": 1, "include_item_in_manufacturing": 0, "valuation_method": "FIFO",
        }, "buat Item beban")
        receipt = self.entry("Material Receipt", item, OPENING_QTY, t_warehouse=self.fx.warehouse,
                             basic_rate=OPENING_RATE)
        name = flow.py_write("POST", "/api/resource/Stock Entry", receipt, "buat stok awal")["name"]
        flow.py_write("PUT", f"/api/resource/Stock Entry/{name}", {"docstatus": 1}, "submit stok awal")
        if self.history:
            seed_history(item, self.fx.warehouse, name, self.history)
        template = self.entry("Material Issue", item, 1, s_warehouse=self.fx.warehouse)
        return Case("Stock Entry", template, ["name", "posting_date", "purpose"],
                    lambda submitted: self.verify(item, submitted))

    def verify(self, item, submitted):
        """Daftar pelanggaran integritas setelah beban; `submitted` jumlah submit yang dijawab berhasil."""
        opening = OPENING_QTY + self.history
        fields = ["voucher_no", "actual_qty", "qty_after_transaction", "stock_value_difference"]
        ledger = flow.py_list("Stock Ledger Entry", {"item_code": item, "is_cancelled": 0}, fields, limit=1000000)
        bins = flow.py_list("Bin", {"item_code": item, "warehouse": self.fx.warehouse},
                            ["actual_qty", "stock_value"])
        issues = [r for r in ledger if float(r["actual_qty"]) < 0]
        count = len(issues)
        total = sum(float(r["actual_qty"]) for r in ledger)
        value = sum(float(r["stock_value_difference"]) for r in ledger)
        balance, worth = (float(bins[0]["actual_qty"]), float(bins[0]["stock_value"])) if bins else (0.0, 0.0)
        problems = []
        if count != submitted:
            problems.append(f"{submitted} submit berhasil, tetapi {count} entri keluar di Stock Ledger")
        if abs(balance - total) > 1e-6 or abs(balance - (opening - count)) > 1e-6:
            problems.append(f"saldo Bin {balance:g}, jumlah Stock Ledger {total:g}, seharusnya {opening - count}")
        running = sorted(round(float(r["qty_after_transaction"]), 6) for r in issues)
        if running != [float(opening - count + i) for i in range(count)]:
            problems.append(f"saldo berjalan ganda atau bolong: {len(set(running))} nilai unik dari {count} entri")
        if abs(worth - value) > 0.01:
            problems.append(f"nilai stok Bin {worth:g} != jumlah selisih nilai {value:g}")
        debit = credit = 0.0
        vouchers = [r["voucher_no"] for r in issues]
        for start in range(0, len(vouchers), 100):
            chunk = vouchers[start:start + 100]
            filters = [["voucher_type", "=", "Stock Entry"], ["voucher_no", "in", chunk], ["is_cancelled", "=", 0]]
            for r in flow.py_list("GL Entry", filters, ["debit", "credit"], limit=1000000):
                debit += float(r["debit"] or 0)
                credit += float(r["credit"] or 0)
        out = -sum(float(r["stock_value_difference"]) for r in issues)
        if abs(debit - credit) > 0.01 or abs(debit - out) > 0.01:
            problems.append(f"GL debit {debit:g}, kredit {credit:g}, nilai keluar {out:g}")
        return problems


class StockHistory(Stock):
    history = HISTORY


BUILDERS = {"journal": Journal, "stock": Stock, "stock-history": StockHistory}


class Worker(threading.Thread):
    def __init__(self, base, case, deadline):
        super().__init__(daemon=True)
        self.base, self.case, self.deadline = base, case, deadline
        self.times, self.errors, self.samples, self.cycles = defaultdict(list), defaultdict(int), [], 0
        self.submits, self.proxied = [], 0

    def request(self, kind, method, path, body=None, query=None):
        start = time.perf_counter()
        status, payload, headers = flow.call(self.base, method, path, body=body, query=query, timeout=60)
        elapsed = time.perf_counter() - start
        if self.base != flow.PYTHON and flow.by_python(headers):
            self.proxied += 1
        if status not in (200, 202) or not isinstance(payload, dict):
            self.errors[kind] += 1
            if len(self.samples) < 3:
                self.samples.append(f"{kind}: {flow.error_text(status, payload)[:200]}")
            return None
        self.times[kind].append(elapsed)
        if kind == "submit":
            self.submits.append((start, elapsed))
        return payload.get("data") or {}

    def cycle(self):
        collection = f"/api/resource/{self.case.doctype}"
        data = self.request("buat", "POST", collection, json.loads(json.dumps(self.case.template)))
        if not data or not data.get("name"):
            return
        path = f"{collection}/{data['name']}"
        if self.request("submit", "PUT", path, {"docstatus": 1}) is None:
            return
        self.cycles += 1
        self.request("baca", "GET", path)
        query = {"fields": json.dumps(self.case.fields), "limit_page_length": 20, "order_by": "creation desc"}
        self.request("daftar", "GET", collection, query=query)

    def run(self):
        while time.time() < self.deadline:
            self.cycle()


def run_level(side, base, case, users, seconds):
    monitors = {name: Monitor(pattern) for name, pattern in GROUPS.items()}
    deadline = time.time() + seconds
    workers = [Worker(base, case, deadline) for _ in range(users)]
    for monitor in monitors.values():
        monitor.start()
    machine0 = machine_cpu()
    start = time.perf_counter()
    for worker in workers:
        worker.start()
    for worker in workers:
        worker.join()
    wall = time.perf_counter() - start
    machine1 = machine_cpu()
    usage = {name: monitor.finish() for name, monitor in monitors.items()}
    times, errors, samples = defaultdict(list), defaultdict(int), []
    for worker in workers:
        for kind, values in worker.times.items():
            times[kind] += values
        for kind, n in worker.errors.items():
            errors[kind] += n
        samples += worker.samples
    submits = [elapsed for _, elapsed in sorted(s for w in workers for s in w.submits)]
    third = len(submits) // 3
    growth = (statistics.median(submits[:third]), statistics.median(submits[-third:])) if third else None
    return {"side": side, "users": users, "wall": wall, "cycles": sum(w.cycles for w in workers),
            "times": times, "errors": errors, "samples": samples[:3], "usage": usage, "growth": growth,
            "proxied": sum(w.proxied for w in workers),
            "machine_cpu": None if machine0 is None or machine1 is None else machine1 - machine0}


def at(result, kind, q):
    value = percentile(sorted(result["times"].get(kind, [])), q)
    return None if value is None else value * 1000


def report(result):
    side, users, wall = result["side"], result["users"], result["wall"]
    total = sum(len(v) for v in result["times"].values())
    failed = sum(result["errors"].values())
    print(f"\n-- {result['scenario']}, {side}, {users} pengguna, putaran {result['round']}, {wall:.1f} s")
    print(f"siklus selesai {result['cycles']} ({result['cycles'] / wall:.1f}/s), permintaan sukses {total} "
          f"({total / wall:.1f}/s), error {failed}, dilayani Python lewat proxy {result['proxied']}")
    print(f"{'jenis':<8}{'n':>7}{'p50':>9}{'p95':>9}{'p99':>9}{'maks':>9}   (ms)")
    for kind in KINDS:
        values = sorted(result["times"].get(kind, []))
        if values:
            cells = [percentile(values, q) * 1000 for q in (0.5, 0.95, 0.99)] + [values[-1] * 1000]
            print(f"{kind:<8}{len(values):>7}" + "".join(f"{c:>9.1f}" for c in cells))
        if result["errors"].get(kind):
            print(f"{kind:<8}{'error':>7}{result['errors'][kind]:>9}")
    for sample in result["samples"]:
        print("  contoh error " + sample)
    if result["growth"]:
        first, last = (v * 1000 for v in result["growth"])
        print(f"p50 submit sepertiga awal {first:.1f} ms, sepertiga akhir {last:.1f} ms")
    if result["machine_cpu"] is not None:
        print(f"mesin: CPU terpakai {result['machine_cpu']:.1f} s dari {wall * (os.cpu_count() or 1):.0f} s tersedia")
    print("proses: " + "; ".join(f"{name} {u['procs']} proses, CPU {u['cpu_s']:.1f} s, RSS puncak {u['rss_mib']:.0f} MiB"
                                 for name, u in result["usage"].items()))


def median(values):
    values = [v for v in values if v is not None]
    return statistics.median(values) if values else None


def cell(value, digits=0):
    return "-" if value is None else f"{value:.{digits}f}"


def summary(results):
    print(f"\n== Ringkasan beban (median {ROUNDS} putaran; rentang siklus/s antar-putaran; error dijumlah)")
    print(f"{'skenario':<14}{'pengguna':>9} {'sisi':<8}{'siklus/s':>9}{'rentang':>13}{'p95 buat':>10}"
          f"{'p50 submit':>12}{'p95 submit':>12}{'error':>7}{'CPU s':>7}{'RSS MiB':>9}")
    submit = {}
    for scenario in SCENARIOS:
        for users in LEVELS:
            rates = {}
            for side in ("Python", "Rust"):
                runs = [r for r in results
                        if (r["scenario"], r["users"], r["side"]) == (scenario, users, side)]
                if not runs:
                    continue
                group = "server" if side == "Python" else "rust"
                speed = [r["cycles"] / r["wall"] for r in runs]
                rates[side] = statistics.median(speed)
                submit[(scenario, users, side)] = median(at(r, "submit", 0.5) for r in runs)
                print(f"{scenario:<14}{users:>9} {side:<8}{rates[side]:>9.1f}"
                      f"{f'{min(speed):.1f}-{max(speed):.1f}':>13}"
                      f"{cell(median(at(r, 'buat', 0.95) for r in runs)):>10}"
                      f"{cell(submit[(scenario, users, side)], 1):>12}"
                      f"{cell(median(at(r, 'submit', 0.95) for r in runs)):>12}"
                      f"{sum(sum(r['errors'].values()) for r in runs):>7}"
                      f"{cell(median(r['usage'][group]['cpu_s'] for r in runs)):>7}"
                      f"{max(r['usage'][group]['rss_mib'] for r in runs):>9.0f}")
            if rates.get("Python") and "Rust" in rates:
                print(f"{'':<24}throughput Rust/Python: {rates['Rust'] / rates['Python']:.2f}x")
    for (scenario, users, side), value in submit.items():
        fresh = submit.get(("stock", users, side))
        if scenario == "stock-history" and value and fresh:
            print(f"riwayat {HISTORY} entri, {users} pengguna, {side}: p50 submit {value:.1f} ms lawan item baru "
                  f"{fresh:.1f} ms ({(value / fresh - 1) * 100:+.0f}%)")


def check_case(name, case, submitted):
    if case.verify is None:
        return
    try:
        problems = case.verify(submitted)
    except flow.FlowError as e:
        problems = [str(e)]
    flow.check(f"{name}: integritas stok sesudah beban ({submitted} submit)", not problems, "; ".join(problems))


def probe(scenario, builder, side, base):
    """Satu siklus tiap sisi: jalur yang gagal terlihat sebelum beban dinyalakan."""
    case = builder.prepare()
    worker = Worker(base, case, 0)
    worker.cycle()
    ok = worker.cycles == 1 and not worker.errors and not worker.proxied
    flow.check(f"{scenario} {side}: satu siklus berhasil tanpa proxy", ok,
               f"proxy {worker.proxied}; " + "; ".join(worker.samples))
    if ok:
        check_case(f"{scenario} {side} uji awal", case, worker.cycles)


def main(keys_path):
    with open(keys_path) as f:
        keys = json.load(f)
    flow.TOKEN = f"token {keys['api_key']}:{keys['api_secret']}"
    fx = flow.prepare()
    builders = {name: BUILDERS[name](fx) for name in SCENARIOS}
    print(f"beban: skenario {SCENARIOS}, tingkat {LEVELS}, {ROUNDS} putaran, {SECONDS:.0f} s tiap jalan")
    sides = [("Python", flow.PYTHON), ("Rust", flow.RUST)]
    for scenario, builder in builders.items():
        for side, base in sides:
            probe(scenario, builder, side, base)
    if flow.failures:
        sys.exit(1)
    results = []
    for scenario, builder in builders.items():
        for number in range(1, ROUNDS + 1):
            for users in LEVELS:
                for side, base in sides if number % 2 else reversed(sides):
                    try:
                        case = builder.prepare()
                    except flow.FlowError as e:
                        flow.check(f"{scenario} {side}: persiapan", False, str(e))
                        continue
                    warm = run_level(side, base, case, min(users, 2), WARMUP)
                    result = run_level(side, base, case, users, SECONDS)
                    result.update(scenario=scenario, round=number)
                    results.append(result)
                    report(result)
                    check_case(f"{scenario} {side} {users} pengguna putaran {number}", case,
                               warm["cycles"] + result["cycles"])
    summary(results)
    if flow.failures:
        print(f"{len(flow.failures)} pemeriksaan gagal")
    sys.exit(1 if flow.failures else 0)


if __name__ == "__main__":
    main(sys.argv[1])
