# ADR-003: Pembagian job terjadwal selama transisi

**Status:** Diterima (22 Des 2026), opsi 1: Rust satu-satunya scheduler  
**Tugas terkait:** FRM-07-001, FRM-07-002, QMS-08-001

## Konteks

- `frappe_core::scheduler` menghitung jadwal sama dengan Frappe. Status job disimpan di tabel yang sama (`Scheduled Job Type.last_execution`, `stopped`, dan `Scheduled Job Log`), dengan nama method Python yang sama.
- Selama transisi ([ADR-001](ADR-001-database.md)), job yang belum diport tetap ada di `hooks.py` Python.
- Bila scheduler Python dan Rust sama-sama aktif, satu job bisa jalan dua kali karena keduanya tidak memakai kunci bersama. Flag `stopped` dibaca kedua runtime, jadi tidak bisa dipakai untuk mematikan job hanya di Python.

## Keputusan

1. **Proses scheduler Python dimatikan.** Hentikan proses `bench schedule` (baris `schedule:` di `Procfile`, atau program `*-frappe-schedule` di supervisor). Worker RQ Python tetap jalan.
   - Jangan memakai `bench disable-scheduler`. Perintah itu mengubah `System Settings.enable_scheduler`, yang nanti juga dibaca scheduler Rust.
2. **Scheduler Rust menjalankan setiap tick untuk semua baris `Scheduled Job Type` yang tidak `stopped`.** Ada dua jenis baris:
   - Method yang terdaftar di Rust (`registry.scheduler_event`) dijalankan langsung oleh Rust.
   - Method lain diteruskan ke Python lewat `Forwarder`. `BenchForwarder` menjalankan satu proses `bench --site <site> execute` per tick. Proses itu memanggil `ScheduledJobType.enqueue()` milik Frappe untuk setiap baris yang jatuh tempo. Antrian RQ, timeout, pencegahan job ganda (`scheduled_job||<name>`), dan log tetap ditangani Frappe.
3. **Konfigurasi scheduler Rust harus sama dengan Python:** nama site (`frappe.local.site`) dan `scheduler_interval`. Kalau berbeda, offset job Maintenance dan jadwal `All` bergeser. Python tetap memeriksa ulang jatuh temponya.
4. **Baris yang tidak dikenal tidak dihapus Rust.** `sync_jobs` Python (`bench migrate`) tetap yang mengurus baris job Python.

## Konsekuensi

- (+) Satu sumber jadwal dan tidak ada job ganda. Job berpindah dari Python ke Rust cukup dengan mendaftarkannya di Rust, tanpa mengubah ERPNext.
- (+) Job Python tetap berjalan di worker dengan antrian dan log yang sama seperti sebelumnya.
- (-) Setiap tick yang punya job Python jatuh tempo memulai satu proses Python singkat (beberapa detik, untuk memuat Frappe). Bila proses tick sebelumnya belum selesai, tick itu dilewati, dan job tetap jatuh tempo di tick berikutnya.
- (-) `enable_scheduler`, `pause_scheduler`, `maintenance_mode`, dan site dorman belum dibaca Rust. Ini harus ada sebelum proses loop di-deploy (FRM-07-001 atau FRM-06).

## Pilihan yang tidak dipakai

- **Python tetap scheduler utama** dan memanggil Rust lewat HTTP. Opsi ini butuh patch di app Frappe dan menunggu FRM-06.
- **Bagi per job** dengan menghapus job yang diport dari `hooks.py` di fork ERPNext. Fork itu harus dirawat setiap ERPNext diperbarui.
