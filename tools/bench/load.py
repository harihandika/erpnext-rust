"""Uji beban erpnext-server (Rust, :8001) dan ERPNext Python (:8000) di bench yang sama (GRAND-PLAN fase 0 butir 4).

Beban: tiap pengguna virtual mengulang satu siklus:

    POST Journal Entry (draf) -> PUT docstatus 1 (submit) -> GET dokumennya -> GET daftar 20 Journal Entry terbaru

Journal Entry dipilih karena menulis GL Entry tanpa mengunci baris bersama (tidak seperti Bin pada order dan
transaksi stok), jadi yang terukur adalah server, bukan antrean kunci. Tiap sisi dijalankan bergantian pada tiap
tingkat konkurensi, dengan jeda pemanasan. Dicetak: throughput, persentil latensi per jenis permintaan, jumlah dan
contoh error, serta CPU dan memori proses server (`gunicorn`, `erpnext-server`, `postgres`) dari `ps`.

    python load.py <keys.json>

Variabel lingkungan: FLOW_PYTHON_URL, FLOW_RUST_URL (seperti flow.py), LOAD_LEVELS (bawaan "4,16"),
LOAD_SECONDS (bawaan 20), LOAD_WARMUP (bawaan 3). Klien Python memakai satu thread per pengguna dan ikut memakai
CPU mesin yang sama; angkanya untuk membandingkan kedua sisi, bukan batas atas server. Hanya pustaka standar.
"""

import json
import os
import statistics
import subprocess
import sys
import threading
import time
from collections import defaultdict
from datetime import datetime

import flow

LEVELS = [int(v) for v in os.environ.get("LOAD_LEVELS", "4,16").split(",") if v.strip()]
SECONDS = float(os.environ.get("LOAD_SECONDS", "20"))
WARMUP = float(os.environ.get("LOAD_WARMUP", "3"))
GROUPS = {"server": "gunicorn", "rust": "erpnext-server", "postgres": "postgres"}
KINDS = ["buat", "submit", "baca", "daftar"]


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


class Worker(threading.Thread):
    def __init__(self, base, template, deadline):
        super().__init__(daemon=True)
        self.base, self.template, self.deadline = base, template, deadline
        self.times, self.errors, self.samples, self.cycles = defaultdict(list), defaultdict(int), [], 0
        self.proxied = 0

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
            return None, elapsed
        self.times[kind].append(elapsed)
        return payload.get("data") or {}, elapsed

    def run(self):
        while time.time() < self.deadline:
            body = json.loads(json.dumps(self.template))
            data, _ = self.request("buat", "POST", "/api/resource/Journal Entry", body)
            if not data or not data.get("name"):
                continue
            name = data["name"]
            path = f"/api/resource/Journal Entry/{name}"
            self.request("submit", "PUT", path, {"docstatus": 1})
            self.request("baca", "GET", path)
            query = {"fields": json.dumps(["name", "posting_date", "total_debit"]), "limit_page_length": 20,
                     "order_by": "creation desc"}
            self.request("daftar", "GET", "/api/resource/Journal Entry", query=query)
            self.cycles += 1


def run_level(side, base, template, users, seconds):
    monitors = {name: Monitor(pattern) for name, pattern in GROUPS.items()}
    deadline = time.time() + seconds
    workers = [Worker(base, template, deadline) for _ in range(users)]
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
    return {"side": side, "users": users, "wall": wall, "cycles": sum(w.cycles for w in workers),
            "times": times, "errors": errors, "samples": samples[:3], "usage": usage,
            "proxied": sum(w.proxied for w in workers),
            "machine_cpu": None if machine0 is None or machine1 is None else machine1 - machine0}


def report(result):
    side, users, wall = result["side"], result["users"], result["wall"]
    total = sum(len(v) for v in result["times"].values())
    failed = sum(result["errors"].values())
    print(f"\n-- {side}, {users} pengguna, {wall:.1f} s")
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
    usage = result["usage"]
    if result["machine_cpu"] is not None:
        print(f"mesin: CPU terpakai {result['machine_cpu']:.1f} s dari {wall * (os.cpu_count() or 1):.0f} s tersedia")
    print("proses: " + "; ".join(f"{name} {u['procs']} proses, CPU {u['cpu_s']:.1f} s, RSS puncak {u['rss_mib']:.0f} MiB"
                                 for name, u in usage.items()))


def journal_template(fx, cost_center):
    company = flow.py_doc("Company", fx.company)
    income = company.get("default_income_account")
    today = datetime.now(flow.JAKARTA).date().isoformat()
    row = {"cost_center": cost_center}
    return {"voucher_type": "Journal Entry", "company": fx.company, "posting_date": today,
            "user_remark": f"load {flow.TAG}",
            "accounts": [{"account": fx.cash, "debit_in_account_currency": 1000, **row},
                         {"account": income, "credit_in_account_currency": 1000, **row}]}


def main(keys_path):
    with open(keys_path) as f:
        keys = json.load(f)
    flow.TOKEN = f"token {keys['api_key']}:{keys['api_secret']}"
    fx = flow.prepare()
    cost_center = flow.py_doc("Company", fx.company).get("cost_center")
    template = journal_template(fx, cost_center)
    print(f"beban: siklus Journal Entry (buat, submit, baca, daftar); tingkat {LEVELS}, {SECONDS:.0f} s tiap jalan")
    sides = [("Python", flow.PYTHON), ("Rust", flow.RUST)]
    # Satu siklus tiap sisi dulu: jalur yang gagal terlihat sebelum beban dinyalakan.
    for side, base in sides:
        probe = Worker(base, template, 0)
        data, _ = probe.request("buat", "POST", "/api/resource/Journal Entry", json.loads(json.dumps(template)))
        ok = bool(data and data.get("name"))
        flow.check(f"{side}: Journal Entry bisa dibuat", ok, "; ".join(probe.samples))
        if ok:
            probe.request("submit", "PUT", f"/api/resource/Journal Entry/{data['name']}", {"docstatus": 1})
            flow.check(f"{side}: Journal Entry bisa di-submit", not probe.errors, "; ".join(probe.samples))
    if flow.failures:
        sys.exit(1)
    results = []
    for users in LEVELS:
        for side, base in sides:
            run_level(side, base, template, min(users, 2), WARMUP)
            results.append(run_level(side, base, template, users, SECONDS))
            report(results[-1])
    print("\n== Ringkasan beban (Python vs Rust)")
    print(f"{'pengguna':<10}{'sisi':<8}{'siklus/s':>10}{'req/s':>9}{'p95 submit':>12}{'p95 daftar':>12}{'error':>7}"
          f"{'CPU server s':>14}{'RSS server MiB':>16}")
    by = {(r["side"], r["users"]): r for r in results}
    for users in LEVELS:
        for side, _ in sides:
            r = by[(side, users)]
            ok = sum(len(v) for v in r["times"].values())
            p95 = {k: percentile(sorted(r["times"].get(k, [])), 0.95) for k in ("submit", "daftar")}
            cells = ["-" if v is None else f"{v * 1000:.0f}" for v in (p95["submit"], p95["daftar"])]
            group = r["usage"]["server" if side == "Python" else "rust"]
            print(f"{users:<10}{side:<8}{r['cycles'] / r['wall']:>10.1f}{ok / r['wall']:>9.1f}{cells[0]:>12}"
                  f"{cells[1]:>12}{sum(r['errors'].values()):>7}{group['cpu_s']:>14.1f}{group['rss_mib']:>16.0f}")
        py, rs = by[("Python", users)], by[("Rust", users)]
        if py["cycles"] and rs["cycles"]:
            print(f"{'':<10}throughput Rust/Python: {(rs['cycles'] / rs['wall']) / (py['cycles'] / py['wall']):.2f}x")
    sys.exit(0)


if __name__ == "__main__":
    main(sys.argv[1])
