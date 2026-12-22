# Serah terima: ERPNext -> Rust, fase 0

**Tanggal:** 22 Des 2026  
**Lokasi:** `C:\Users\danar\Project\2026\erpnext-rust`, repo GitHub privat [harihandika/erpnext-rust](https://github.com/harihandika/erpnext-rust) (branch `main`). Di laptop lain: `gh repo clone harihandika/erpnext-rust`.  
**Sumber acuan:** `..\erpnext` (frappe/erpnext `develop` commit `d3b730007`). Kode Frappe acuan diambil dari frappe/frappe `develop`.

## Tujuan

Menulis ulang ERPNext ke Rust modul demi modul. Langkah ini mengikuti [ADR-001](keputusan/ADR-001-database.md): Rust memakai database yang sama dengan ERPNext, dan skema baru menyusul setelah Python dimatikan. Fase 0 membangun inti framework (`frappe_meta`, `frappe_core`) dan membuktikannya di modul pilot `erp_quality`.

## Yang sudah jadi (terverifikasi)

Verifikasi utama sekarang lewat **CI GitHub Actions** (ubuntu; [ci.yml](../.github/workflows/ci.yml)): fmt, clippy `--all-features -D warnings`, lalu tes di memori dan di PostgreSQL 18 (container sekali pakai). Run terakhir untuk commit `f8cabc6` (22 Des 2026) lulus: **93 tes, 0 gagal** di memori dan di PostgreSQL.

Sebelumnya di laptop ini 74 tes lulus di memori dan PostgreSQL 18.7 lokal (`erprust_test`). Tes lokal sekarang terhalang antivirus kantor (lihat Kendala lingkungan).

Isi `frappe_core`:

| Modul `frappe_core` | Isi | Port dari |
|---|---|---|
| `conf` | `SiteConfig::load` (`common_site_config.json` ditimpa `site_config.json`), `is_set` dengan truthiness Python, `truthy` | `frappe/config.py` |
| `context` | `Registry` (meta DocType, variabel naming series, hook permission, job terjadwal), `Ctx` (store, user, jam, `NumberSettings`, flags, setting permission), `Ctx::transaction` bersarang, `Ctx::with_flags` | `frappe.local` |
| `store` | trait `Store` (find/insert/update/delete/next_series/transaksi, `singles`/`set_singles`), `MemoryStore`, `test_store` (memori atau PostgreSQL) | `frappe.db` |
| `pg` (fitur `postgres`) | `PgStore`: `Store` untuk PostgreSQL, kolom dari `information_schema`, `tabSingles`, `temp_schema` untuk tes paralel | `frappe/database/postgres` |
| `single` | Single DocType: `get_doc`, `get_value` (cast ala Frappe), `set_value`, `system_setting` (`frappe.get_system_settings`); dipakai pipeline dokumen otomatis, nilai tulisan Python dinormalkan | `database.py` (`get_single_value` dkk.), `document.py` (`update_single`) |
| `defaults` | `get_default`/`set_default`, `get_global`/`set_global` di `tabDefaultValue` | `frappe/defaults.py`, `frappe.db.get_global` |
| `document` | trait `Controller` (17 hook default kosong), `new_doc`, `get`, `insert`, `save`, `submit`, `cancel`, `amend`, `delete`, `has_value_changed`; cek permission dan reset `permlevel` | `frappe/model/document.py` |
| `permissions` | `Perm`, `roles`, `role_permissions` (`if_owner`), `has_permission`, `check`/`check_doc`, User Permission, share, `permlevel_access`, `get_list` tersaring | `frappe/permissions.py`, `share.py`, `database/query.py` |
| `users` | `add_user`, `add_role`, `add_user_permission`, `add_share`; JSON DocType inti di `CORE_DOCTYPE_JSON` | `frappe/core/doctype/*` |
| `scheduler` | `Frequency`, `sync_jobs`, `next_execution`, `Cron` (semantik croniter), `run_pending` + Scheduled Job Log, `Forwarder`/`BenchForwarder` untuk job Python, `tick` (`is_scheduler_inactive`, `is_dormant`, `schedule_jobs_based_on_activity`, `disabled_apps`), `set_scheduler_enabled`, `SchedulerSettings::load`, `sleep_duration` | `frappe/utils/scheduler.py`, `scheduled_job_type.py`, `frappe/apps.py` |
| `nestedset` | pohon `lft`/`rgt`: `on_update`, `on_trash`, `validate_parent`, `ancestors_of`, `descendants_of`, `rebuild_tree` | `frappe/utils/nestedset.py` |
| `naming` | field:, naming_series:, format:, ekspresi `#`, Prompt, hash, amend `NAMA-1` | `frappe/model/naming.py` |
| `validate` | mandatory, Link/Dynamic Link, Select, fetch_from, non_negative, panjang, allow_on_submit | `base_document.py` |
| `num` | `rounded` (3 metode), `flt`, `cint`, presisi field | `frappe/utils/data.py` |
| `schema` | `create_table(dt, Dialect)`, `series_table`, `singles_table` untuk MariaDB dan PostgreSQL | `frappe/database/{mariadb,postgres}/schema.py` |

Bukti di tes:

- [pipeline.rs](../crates/erp_quality/tests/pipeline.rs): urutan hook sama dengan Frappe, rollback, konflik `modified`, dan User Permission pada pohon.
- [ported_python.rs](../crates/erp_quality/tests/ported_python.rs): 24 tes Python Quality yang diport, termasuk pohon Quality Procedure dan bagian permission (`as_user`).
- [submittable.rs](../crates/frappe_core/tests/submittable.rs): siklus submit, cancel, dan amend.
- [scheduler.rs](../crates/erp_quality/tests/scheduler.rs): job review Quality lewat scheduler (offset site, sekali sehari, log), job gagal di-rollback, job `stopped` dilewati, dan job Python diteruskan sekali per tick (dilewati bila proses bench sebelumnya belum selesai).
- [singles.rs](../crates/frappe_core/tests/singles.rs): port tes Single dari `test_db.py` dan `test_document.py` (load, simpan pertama, konflik, permission, field virtual, cast `get_single_value`) dan nilai yang ditulis Python (`true`, waktu tanpa mikrodetik, custom field tetap ada).
- [scheduler_status.rs](../crates/frappe_core/tests/scheduler_status.rs): port `test_is_dormant` dan `test_once_a_day_for_dormant`, scheduler tidak aktif karena site config atau `enable_scheduler`, default global, dan `tick` yang melewati job app di `disabled_apps`.
- [permissions.rs](../crates/frappe_core/tests/permissions.rs): role dan `if_owner`, User Permission (Link, baris anak, strict), share, `permlevel`, dan pesan error yang sama dengan Frappe.

Status per tugas ada di [status.json](rencana-kerja/status.json). Setelah mengubahnya, jalankan `python -I tools\gen_plan.py`.

## Belum diuji / asumsi

- **Tes PostgreSQL berjalan otomatis bila `FRAPPE_TEST_PG_URL` ada** (lokal: variabel pengguna dari `tools\setup_test_pg.ps1`; CI: di-set di `ci.yml`).
  - Tiap tes memakai skema sementara `frappe_test_*` yang dihapus setelah selesai.
  - Tanpa variabel itu, tes memakai memori.
  - Buka terminal baru setelah variabel diubah.
- Temuan dari PostgreSQL: dokumen yang dibaca membawa kolom opsional bernilai NULL. Sekarang `from_row` membuang nilai NULL, sehingga dokumen sama persis di semua store.
- DDL MariaDB belum pernah dijalankan; MariaDB `Store` belum ada.
- **Permission (FRM-05)** hanya diuji di pipeline dan `get_list`; belum ada login, sesi, token API, hashing password, atau saring field `permlevel` saat baca. Syarat list dievaluasi per baris, belum di SQL.
- `users::add_*` menulis baris langsung tanpa controller User/User Permission (validasi duplikat default dan sebagainya belum ada).
- `ignore_permissions` berlaku untuk seluruh `Ctx`, jadi simpan bertingkat di hook ikut dilewati. Di Python flag ini per dokumen.
- Belum ada di pipeline: cek back-link saat delete, Version log, unique (dibebankan ke index DB), `set_only_once`, naming autoincrement/UUID/Document Naming Rule.
- Laporan Review belum diport (menunggu FRM-08-001). Endpoint `add_node` menunggu FRM-06.
- Single DocType belum punya cache nilai per request (`frappe.db.value_cache`), dan Single tidak bisa dihapus lewat `document::delete`.
- **Scheduler: Rust satu-satunya scheduler** ([ADR-003](keputusan/ADR-003-scheduler-transisi.md), diterima). Proses `bench schedule` Python dimatikan, dan job Python diteruskan lewat `BenchForwarder`.
  - Satu putaran per site memakai `scheduler::tick`; `run_pending` saja tidak mengecek scheduler aktif.
  - Belum ada: proses loop dan antrian untuk job Rust (FRM-07-001).
  - Beda dengan Frappe: `is_dormant` dan `schedule_jobs_based_on_activity` tidak di-cache satu jam, dan keduanya membaca seluruh tabel User/Scheduled Job Log (Store belum punya `order_by`/`limit`). Cek dorman hanya aktif untuk site Frappe Cloud.
  - `SchedulerSettings::load` belum diuji dengan folder `sites` bench sungguhan.
  - `BenchForwarder` baru diuji pada bentuk perintahnya. Ekspresinya sudah dicek dengan `eval` Python tiruan, tetapi belum dijalankan dengan `bench` sungguhan.
  - Selama proses `bench schedule` Python masih jalan, jangan menjalankan `run_pending` di site itu.

## Cara menambah modul (pola reusable)

1. Salin JSON DocType dengan `python -I tools\sync_doctypes.py ..\erpnext <folder_modul> crates\<crate>`.
2. Pakai `build.rs` yang sama dengan [erp_quality/build.rs](../crates/erp_quality/build.rs). Struct, `DOCTYPES`, dan `DOCTYPE_JSON` dibangkitkan otomatis.
3. Logika Python ditulis sebagai `impl Controller for <Struct>` dengan hook yang dibutuhkan saja. Contoh: [controllers.rs](../crates/erp_quality/src/controllers.rs).
4. Port tes Python ke `tests/`. Fixture yang bisa dipakai ulang ada di [common/mod.rs](../crates/erp_quality/tests/common/mod.rs): `setup` (registri + DocType inti + `test_store`), `ctx`, `doc(json!)`, `freeze`, `fenced_user` (pengganti `make_fenced_user` + `as_user`).
5. Tulis `pub fn register(reg)` di crate modul (DocType + `scheduler_event` dari `hooks.py`, contoh [lib.rs](../crates/erp_quality/src/lib.rs)) dan daftarkan `frappe_core::CORE_DOCTYPE_JSON` di registri. `insert(ignore_permissions=True)` ditulis `ctx.with_flags(|f| f.ignore_permissions = true, |ctx| document::insert(ctx, &mut d))`.

Aturan:

- Kode modul tidak menulis SQL. Semua akses data lewat `ctx.store` atau `document::*` ([ADR-001](keputusan/ADR-001-database.md)).
- Pipeline sinkron ([ADR-002](keputusan/ADR-002-pipeline-sinkron.md)).
- File yang memuat penanda `scaffold` dikelola `tools/gen_docs.py`.

## Kendala lingkungan

- Toolchain yang dipakai `stable-x86_64-pc-windows-gnu`. Tambahkan `C:\Users\danar\.cargo\bin` ke PATH di setiap shell baru.
- MinGW-w64 (WinLibs GCC 16.2, MSVCRT) dipasang 22 Des 2026 lewat winget, dan `mingw64\bin` sudah ada di PATH pengguna.
  - Terbukti: proyek uji dengan `tokio` + `mysql` berhasil dibangun dan dijalankan.
  - Terbukti: 50 tes workspace tetap lulus.
- `tracing-subscriber` masih tanpa fitur `ansi` (dimatikan saat toolchain belum ada). Fitur itu boleh dinyalakan lagi.
- Database lokal: layanan **PostgreSQL 18** (port 5432, butuh password), tanpa MariaDB. Pemilik memilih PostgreSQL 18 untuk database uji.
- MSRV 1.85: jangan memakai let-chains.
- **Antivirus kantor (Trend Micro Apex One)** memblokir program tes yang baru dibuat `cargo`, misalnya `erp_projects-*.exe`, dengan peringatan "Newly Encountered Program Detected". Akibatnya tes gagal dengan `Access is denied (os error 5)`.
  - Peringatan ini muncul lagi setiap build karena nama file dan hash program berubah.
  - Pemilik akan meminta IT mengecualikan `target\` dan `C:\Users\danar\.cargo\`.
  - Sampai pengecualian itu ada, jangan menjalankan `cargo test` atau `cargo clippy` tanpa persetujuan pemilik. Verifikasi lewat push ke GitHub (CI). `cargo fmt` aman karena tidak membuat program baru.

## Langkah berikutnya (urut)

1. Sisa FRM-03-001: pool koneksi (`r2d2`), lalu `Store` MariaDB bila dibutuhkan.
2. Uji di salinan database ERPNext sungguhan (tabel dibuat `bench migrate`, bukan oleh Rust).
3. FRM-03-002: sinkron kolom (ALTER) ke tabel yang sudah ada.
4. Uji `BenchForwarder` dan `SchedulerSettings::load` di bench sungguhan (salinan site ERPNext).
5. Setelah pengecualian antivirus ada: jalankan tes lokal lagi dan cek sisa skema `frappe_test_*` dari run yang dihentikan 22 Des 2026.
6. FRM-06 HTTP bersama sisa FRM-05-001 (login, sesi, token, password), saring field `permlevel`, dan proses loop scheduler.
7. **Keputusan frontend** (FRM-01-003): meniru API Frappe atau UI baru.
