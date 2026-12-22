"""Persiapan dan pemeriksaan site bench uji untuk workflow `bench.yml`.

Dijalankan dengan Python bench dari folder `sites`:

    ../env/bin/python prepare.py <site> keys|scheduler|check-scheduler <file.json>

- `keys`: API key Administrator ke `<file.json>`, dan zona waktu System Settings `Asia/Jakarta` (beda dengan UTC
  runner dan bawaan Frappe `Asia/Kolkata`, supaya terlihat apakah Rust memakainya).
- `scheduler`: satu job `All` dibuat jatuh tempo dan dicatat (`create_log`), scheduler dinyalakan, tick 10 detik.
  Hasilnya (nama job) ditulis ke `<file.json>`.
- `check-scheduler`: membaca `<file.json>` dari langkah `scheduler`, lalu memeriksa job itu dijalankan worker
  setelah diteruskan Rust, dan `sync_jobs` Rust tidak membuat baris ganda.
"""

import json
import sys
from collections import Counter

import frappe

RUST_JOBS = ["erpnext.quality_management.doctype.quality_review.quality_review.review"]


def keys(_):
    from frappe.core.doctype.user.user import generate_keys

    result = generate_keys("Administrator")
    frappe.db.set_single_value("System Settings", "time_zone", "Asia/Jakarta")
    frappe.clear_cache()
    return result


def scheduler(_):
    from frappe.installer import update_site_config
    from frappe.utils.scheduler import enable_scheduler

    job = frappe.get_all(
        "Scheduled Job Type",
        filters={"frequency": "All", "stopped": 0},
        pluck="name",
        order_by="name asc",
        limit=1,
    )[0]
    frappe.db.set_value(
        "Scheduled Job Type",
        job,
        {"create_log": 1, "last_execution": "2000-01-01 00:00:00"},
        update_modified=False,
    )
    enable_scheduler()
    update_site_config("scheduler_tick_interval", 10)
    return {"job": job}


def check_scheduler(previous):
    job = previous["job"]
    errors = []
    logs = frappe.get_all(
        "Scheduled Job Log", filters={"scheduled_job_type": job}, fields=["status", "creation"]
    )
    if not logs:
        errors.append(f"Tidak ada Scheduled Job Log untuk {job}: job tidak diteruskan atau tidak dijalankan worker")
    last = frappe.db.get_value("Scheduled Job Type", job, "last_execution")
    if not last or str(last).startswith("2000"):
        errors.append(f"last_execution {job} tidak berubah: {last}")
    methods = Counter(frappe.get_all("Scheduled Job Type", pluck="method"))
    dupes = {m: n for m, n in methods.items() if n > 1}
    if dupes:
        errors.append(f"Baris Scheduled Job Type ganda: {dupes}")
    missing = [m for m in RUST_JOBS if m not in methods]
    if missing:
        errors.append(f"Job Rust tidak ada: {missing}")
    return {"job": job, "logs": logs, "last_execution": last, "errors": errors}


ACTIONS = {"keys": keys, "scheduler": scheduler, "check-scheduler": check_scheduler}


def main(site, action, path):
    previous = {}
    if action == "check-scheduler":
        with open(path) as f:
            previous = json.load(f)
    frappe.init(site, sites_path=".")
    frappe.connect()
    try:
        result = ACTIONS[action](previous)
        frappe.db.commit()
    finally:
        frappe.destroy()
    with open(path, "w") as f:
        json.dump(result, f, default=str)
    if result.get("errors") is not None:
        print(json.dumps({k: v for k, v in result.items()}, default=str, indent=1))
        if result["errors"]:
            sys.exit(1)


if __name__ == "__main__":
    main(*sys.argv[1:4])
