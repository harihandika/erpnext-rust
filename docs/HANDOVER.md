# Serah terima: ERPNext -> Rust, fase 0

**Tanggal:** 22 Des 2026  
**Lokasi:** `C:\Users\danar\Project\2026\erpnext-rust`. Folder ini belum menjadi repo git: belum ada commit dan belum di-push.  
**Sumber acuan:** `..\erpnext` (frappe/erpnext `develop` commit `d3b730007`). Kode Frappe acuan diambil dari frappe/frappe `develop`.

## Tujuan

Menulis ulang ERPNext ke Rust modul demi modul. Langkah ini mengikuti [ADR-001](keputusan/ADR-001-database.md): Rust memakai database yang sama dengan ERPNext, dan skema baru menyusul setelah Python dimatikan. Fase 0 membangun inti framework (`frappe_meta`, `frappe_core`) dan membuktikannya di modul pilot `erp_quality`.

## Yang sudah jadi (terverifikasi)

Pada 22 Des 2026, `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, dan `cargo test --workspace` lulus: **74 tes, 0 gagal**, baik di memori maupun di **PostgreSQL 18.7** lokal (database `erprust_test`).

Setelah itu `Forwarder`/`BenchForwarder` (ADR-003) ditambahkan. Tes scheduler-nya lulus, dan tes penuh di PostgreSQL menghasilkan 77 lulus dan 0 gagal. Tetapi tes `erp-projects` diblokir antivirus kantor (lihat Kendala lingkungan), dan clippy menolak satu baris yang kemudian diperbaiki.

Setelah perbaikan itu, CI GitHub Actions (ubuntu, commit `627d8c8`) lulus untuk fmt, clippy, dan **77 tes dengan 0 gagal** di memori. Yang belum diulang: tes PostgreSQL dan clippy `--all-features` (CI belum punya PostgreSQL).

Isi `frappe_core`:

| Modul `frappe_core` | Isi | Port dari |
|---|---|---|
| `context` | `Registry` (meta DocType, variabel naming series, hook permission, job terjadwal), `Ctx` (store, user, jam, `NumberSettings`, flags, setting permission), `Ctx::transaction` bersarang, `Ctx::with_flags` | `frappe.local` |
| `store` | trait `Store` (find/insert/update/delete/next_series/transaksi), `MemoryStore`, `test_store` (memori atau PostgreSQL) | `frappe.db` |
| `pg` (fitur `postgres`) | `PgStore`: `Store` untuk PostgreSQL, kolom dari `information_schema`, `temp_schema` untuk tes paralel | `frappe/database/postgres` |
| `document` | trait `Controller` (17 hook default kosong), `new_doc`, `get`, `insert`, `save`, `submit`, `cancel`, `amend`, `delete`, `has_value_changed`; cek permission dan reset `permlevel` | `frappe/model/document.py` |
| `permissions` | `Perm`, `roles`, `role_permissions` (`if_owner`), `has_permission`, `check`/`check_doc`, User Permission, share, `permlevel_access`, `get_list` tersaring | `frappe/permissions.py`, `share.py`, `database/query.py` |
| `users` | `add_user`, `add_role`, `add_user_permission`, `add_share`; JSON DocType inti di `CORE_DOCTYPE_JSON` | `frappe/core/doctype/*` |
| `scheduler` | `Frequency`, `sync_jobs`, `next_execution`, `Cron` (semantik croniter), `run_pending` + Scheduled Job Log, `Forwarder`/`BenchForwarder` untuk job Python, `sleep_duration` | `frappe/utils/scheduler.py`, `scheduled_job_type.py` |
| `nestedset` | pohon `lft`/`rgt`: `on_update`, `on_trash`, `validate_parent`, `ancestors_of`, `descendants_of`, `rebuild_tree` | `frappe/utils/nestedset.py` |
| `naming` | field:, naming_series:, format:, ekspresi `#`, Prompt, hash, amend `NAMA-1` | `frappe/model/naming.py` |
| `validate` | mandatory, Link/Dynamic Link, Select, fetch_from, non_negative, panjang, allow_on_submit | `base_document.py` |
| `num` | `rounded` (3 metode), `flt`, `cint`, presisi field | `frappe/utils/data.py` |
| `schema` | `create_table(dt, Dialect)` dan `series_table` untuk MariaDB dan PostgreSQL | `frappe/database/{mariadb,postgres}/schema.py` |

Bukti di tes:

- [pipeline.rs](../crates/erp_quality/tests/pipeline.rs): urutan hook sama dengan Frappe, rollback, konflik `modified`, dan User Permission pada pohon.
- [ported_python.rs](../crates/erp_quality/tests/ported_python.rs): 24 tes Python Quality yang diport, termasuk pohon Quality Procedure dan bagian permission (`as_user`).
- [submittable.rs](../crates/frappe_core/tests/submittable.rs): siklus submit, cancel, dan amend.
- [scheduler.rs](../crates/erp_quality/tests/scheduler.rs): job review Quality lewat scheduler (offset site, sekali sehari, log), job gagal di-rollback, job `stopped` dilewati, dan job Python diteruskan sekali per tick (dilewati bila proses bench sebelumnya belum selesai).
- [permissions.rs](../crates/frappe_core/tests/permissions.rs): role dan `if_owner`, User Permission (Link, baris anak, strict), share, `permlevel`, dan pesan error yang sama dengan Frappe.

Status per tugas ada di [status.json](rencana-kerja/status.json). Setelah mengubahnya, jalankan `python -I tools\gen_plan.py`.

## Belum diuji / asumsi

- **Tes PostgreSQL berjalan otomatis bila `FRAPPE_TEST_PG_URL` ada** (variabel pengguna, dibuat `tools\setup_test_pg.ps1`).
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
- **Scheduler: Rust satu-satunya scheduler** ([ADR-003](keputusan/ADR-003-scheduler-transisi.md), diterima). Proses `bench schedule` Python dimatikan, dan job Python diteruskan lewat `BenchForwarder`.
  - Belum ada: proses loop, antrian untuk job Rust (FRM-07-001), dan cek `enable_scheduler`/`pause_scheduler`/`maintenance_mode`/site dorman.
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
  - Sampai pengecualian itu ada, jangan menjalankan `cargo test` atau `cargo clippy` tanpa persetujuan pemilik.

## Langkah berikutnya (urut)

1. Sisa FRM-03-001: pool koneksi (`r2d2`), lalu `Store` MariaDB bila dibutuhkan.
2. Uji di salinan database ERPNext sungguhan (tabel dibuat `bench migrate`, bukan oleh Rust).
3. FRM-03-002: sinkron kolom (ALTER) ke tabel yang sudah ada.
4. Setelah pengecualian antivirus ada: jalankan fmt, clippy, dan tes penuh (memori dan PostgreSQL), cek sisa skema `frappe_test_*`, lalu jalankan `python -I tools\gen_plan.py`.
5. FRM-03-004 (DocType Single ke `tabSingles`), lalu sisa FRM-07-002: `is_scheduler_inactive`.
   - Dari site config: `maintenance_mode`, `pause_scheduler`, `disable_scheduler`.
   - Dari `System Settings`: `enable_scheduler`. Field ini butuh Single.
   - Lalu `is_dormant`, dan uji `BenchForwarder` di bench sungguhan.
6. FRM-06 HTTP bersama sisa FRM-05-001 (login, sesi, token, password), saring field `permlevel`, dan proses loop scheduler.
7. **Keputusan frontend** (FRM-01-003): meniru API Frappe atau UI baru.
