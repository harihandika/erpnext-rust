# Serah terima: ERPNext -> Rust, fase 0

**Tanggal:** 23 Des 2026  
**Lokasi:** `C:\Users\danar\Project\2026\erpnext-rust`, repo GitHub privat [harihandika/erpnext-rust](https://github.com/harihandika/erpnext-rust) (branch `main`). Di laptop lain: `gh repo clone harihandika/erpnext-rust`.  
**Sumber acuan:** `..\erpnext` (frappe/erpnext `develop` commit `d3b730007`). Kode Frappe acuan diambil dari frappe/frappe `develop`.

## Lanjutkan di sini (23 Des 2026 malam): 4 branch sesi belum digabung

`main` = `19c889c` (CI hijau, 389 tes). Pekerjaan sesudahnya ada di empat branch sesi, semuanya sudah di-push dan
worktree-nya bersih (tidak ada kerja yang hilang bila sesi dihapus). Rincian per tugas ada di `docs/sesi/<nama>.md`
**di branch masing-masing** (belum ada di `main`).

| Branch | Commit terakhir | Commit hijau terakhir | Masalah terbuka |
|---|---|---|---|
| `claude/trx-engine-881cf6` | `1b5f71d` | `1b5f71d` | tidak ada; usul status 17 selesai, 23 dikerjakan dari 40 TRX |
| `claude/accounts-f080c3` | `1b6ee3f` | `cc5dc8d` | clippy `type_complexity` di `crates/erp_accounts/src/reports/billing_gap.rs:353` |
| `claude/stock-d33655` | `e774979` (CI belum selesai saat ditulis) | lihat docs/sesi/stock.md | `03d517f`: import `Decimal` tak terpakai dan `&mut Vec` di `crates/erp_stock/src/reports/ageing.rs` |
| `claude/crm-projects-ccf7c8` | `7c24bba` | kelima crate-nya lulus; run merah karena tes lain | 4 tes PG `erp-accounts --test banking` gagal "out of shared memory" |

Kenapa lambat: Accounts (~280 tugas tersisa) dan Stock (~250) adalah modul terbesar; satu putaran CI ~7 menit;
CI sempat mati karena billing GitHub (sudah beres: repo kini **publik**, Actions gratis); lalu sesi Accounts dan Stock
kena batas kuota 5 jam (reset 19:40 WIB).

Urutan menggabungkan ke `main` (hanya bila pengguna meminta):
1. Perbaiki dua error clippy di atas di branch Accounts dan Stock, tunggu CI hijau.
2. Gabung `trx-engine` dulu: berisi perbaikan tes PG `6a14536` (skema tes dibuat/dihapus bertahap) dan tambahan
   `frappe_core` (`Ctx::rollback_only`, `users::add_roles`, `document::to_row/from_row` publik). Accounts sudah diizinkan
   cherry-pick `6a14536`; konflik di `pg.rs` mungkin muncul, ambil versi trx-engine.
3. Lalu `accounts`, `stock`, `crm-projects`. `erp_crm` dan `erp_maintenance` kini bergantung pada `erp_support`
   (Cargo.lock ikut berubah).
4. Bila "out of shared memory" masih muncul sesudah digabung, naikkan `max_locks_per_transaction` service
   PostgreSQL di `.github/workflows/ci.yml`.
5. Pindahkan status `docs/sesi/*.md` ke `status.json` (skrip seperti di commit `be5866d`), `python -I tools/gen_plan.py`.

Sambungan yang masih harus dibuat antar modul (dari laporan TRX):
- Accounts: panggil `budget_controller::validate_gl_map` di posting GL; buat controller Pricing Rule (Promotional
  Scheme baru menghitung, belum bisa menyimpan).
- Buying: `budget_controller::validate_document` saat submit.
- Stock/Subcontracting: panggil controller subkontrak dari hook dokumen; Serial and Batch Bundle belum ada.
- Modul pemilik posting: daftarkan endpoint pratinjau ledger.
- Masih ditunggu dari inti: Communication/email, `run_doc_method`, `safe_eval`/Jinja, Kanban Board.

Repo sekarang publik: jangan commit kredensial, token, atau data pribadi.

## Sesi paralel 23 Des 2026 (4 sesi lokal, digabung ke `main`)

Empat sesi bekerja di worktree dan branch sendiri, lalu digabung ke `main` tanpa konflik. Catatan rinci per tugas
(yang ada, yang belum, sha CI) ada di [docs/sesi/](sesi/); statusnya sudah dipindahkan ke
[status.json](rencana-kerja/status.json) (115 tugas diperbarui; total 191 selesai, 143 dikerjakan, 1182 belum).

| Sesi | Crate | Isi utama | Catatan |
|---|---|---|---|
| trx-engine | `erp_transactions` | dasar `accounts_controller`, `stock_controller`, `selling/buying_controller`, `get_item_details`, Pricing Rule, GL persediaan, `set_missing_values`, sebagian endpoint TRX-09 | golden test untuk jadwal pembayaran, valuasi, komisi, Pricing Rule, GL persediaan; [trx-engine.md](sesi/trx-engine.md) |
| accounts | `erp_accounts`, `erp_accounts_core` | PCV, Budget, Cost Center Allocation, Dunning, Bank Reconciliation, Accounting Period, Exchange Rate Revaluation, Payment Reconciliation (sebagian), laporan GL/TB/BS/P&L/AR/AP + 10 laporan lain | sebagian laporan golden vs Python; [accounts.md](sesi/accounts.md) |
| stock | `erp_stock`, `erp_stock_core` | Item, Batch, Serial No, repost Material Transfer, Quality Inspection, Material Request, Stock Balance, Pick List | Serial and Batch Bundle belum; [stock.md](sesi/stock.md) |
| crm-projects | `erp_crm`, `erp_projects`, `erp_support`, `erp_maintenance`, `erp_quality` | Lead, Opportunity, Prospect, Contract, Campaign, Appointment, Project/Task, Issue, SLA, Warranty Claim, Maintenance Schedule/Visit | laporan, email, mapper belum; [crm-projects.md](sesi/crm-projects.md) |

Perlu ditindaklanjuti:
- Crate modul (Accounts, Stock, Selling, Buying) belum memanggil controller di `erp_transactions`; ini langkah berikutnya yang paling penting.
- `erp_crm` mengosongkan `autoname` CRM Note dan Prospect Opportunity sebagai workaround: inti memberi baris anak nama hash pada kolom bigint di PostgreSQL. Perbaikan yang benar di `frappe_core`.
- Permintaan ke `frappe_core` dari sesi: `run_doc_method`, `msgprint`, DocType email (Communication, Email Template), evaluator kondisi dan Jinja.
- `erp_transactions::register` belum dipanggil di `erpnext_server::registry()` (server baru mendaftarkan Quality).
- `tools/golden/__pycache__` dikeluarkan dari git dan masuk `.gitignore`.

## Sesi malam 22-23 Des 2026 (cloud, tanpa pengawasan)

Status per tugas ada di [status.json](rencana-kerja/status.json); ringkasannya:

| Bagian | Yang ditambahkan | Bukti |
|---|---|---|
| Framework | cek back-link, Version, opsi Data, DocType inti (FRM-10), Custom Field/Property Setter, rename/merge, komentar/assignment/tag, `search_link`, login password + sesi, antrian job, Script Report, lampiran File, format uang/terbilang | tes `frappe_core`, `frappe_http` |
| Mesin transaksi | `erp_transactions`: `taxes_and_totals`, `status_updater` | dibandingkan dengan Python asli (`tools/golden/`) |
| Model | struct DocType **semua modul** (`tools/sync_models.py`) | `tests/models.rs` di tiap crate (memori + PostgreSQL) |
| Setup | controller 21 master | `crates/erp_setup/tests` |
| Pihak | controller Customer dan Supplier (penamaan, akun per company, limit kredit, pihak internal); sebagian, status `dikerjakan`, belum dibandingkan dengan Python | `crates/erp_party/tests` |
| Master & settings kecil | Project, Asset, Manufacturing, Communication, Telephony, VAT, Buying/Selling/CRM/Global settings, Common Code, dll. (status per tugas di status.json); DocType inti Frappe `Assignment Rule User` ditambahkan | `tests/` di tiap crate |
| Order | Sales Order dan Purchase Order, tautan order -> pengiriman/penerimaan -> invoice (jumlah, persen, status, batas kelebihan) | `crates/erp_accounts/tests/buy_sell_cycle.rs` |
| Accounts | master, bagan akun standar, General Ledger + Payment Ledger, Journal Entry, Sales Invoice, Purchase Invoice, Payment Entry | `crates/erp_accounts_core/tests`, `crates/erp_accounts/tests` |
| Stock | valuasi FIFO/LIFO/Moving Average, Stock Ledger + Bin, master stok, Stock Entry (receipt/issue/transfer), Stock Reconciliation, Purchase Receipt, Delivery Note, GL perpetual inventory | `crates/erp_stock_core/tests`, `crates/erp_stock/tests` |

Tes terakhir di lingkungan cloud (Linux, Rust 1.97, PostgreSQL 16): **268 lulus, 0 gagal** di memori dan di PostgreSQL, clippy `-D warnings` bersih.

**Yang perlu diperhatikan sebelum dipakai sungguhan:**

- Dokumen transaksi (Journal Entry, Sales/Purchase Invoice, Payment Entry, Stock Entry, Stock Reconciliation, Purchase Receipt, Delivery Note) baru diuji dengan skenario buatan sendiri, **belum** dibandingkan dengan ERPNext Python yang berjalan. Yang sudah dibandingkan langsung dengan kode Python asli: `taxes_and_totals`, `status_updater`, FIFO/LIFO, saldo stok, pembulatan, bagan akun standar, pemrosesan dan penyeimbangan peta GL, serta susunan GL Sales Invoice dan Purchase Invoice (bukan validasi dan alur dokumennya).
- `erpnext-server` **belum** mendaftarkan crate modul baru, jadi endpoint HTTP untuk dokumen-dokumen itu masih diteruskan ke Python. Jangan didaftarkan sebelum differential test.
- Delivery Note yang dibuat **setelah** Sales Order ditagih langsung tetap `per_billed` 0 (Python menandainya tertagih).
- Satu peninjauan independen atas kode transaksi menemukan 3 bug (konversi satuan diabaikan, akun beban item stok di Purchase Invoice, status invoice valuta asing); sudah diperbaiki dan diberi test. Konkurensi (mis. dua pembayaran bersamaan) belum diuji.
- `reserved_qty` dan `ordered_qty` di Bin **tidak** diisi oleh Sales/Purchase Order Rust, jadi stok proyeksi dan reorder di Python akan salah bila order dibuat lewat Rust.
- Fitur yang belum ada ditolak dengan pesan "not supported yet" (mis. update stok di invoice, retur, POS, serial/batch, product bundle, tagihan yang menunjuk order saja padahal barang sudah dikirim/diterima).
- Yang **tidak** ditolak dan juga tidak dikerjakan: accounting dimension, payment terms (payment schedule tidak dibuat), pengisian harga dan pajak otomatis (`get_item_details`), batas kredit, budget, dan notifikasi.
- Entri stok mundur atau pembatalan: GL dan rate Material Issue serta Stock Reconciliation sesudahnya di-repost; (juga Delivery Note); bila yang berubah nilainya adalah voucher lain (mis. Material Transfer), seluruh transaksi **ditolak** karena repost antar gudang belum ada.

Menyiapkan PostgreSQL di lingkungan cloud baru:

```bash
pg_ctlcluster 16 main start
sudo -u postgres psql -c "create role erprust_test login password 'erprust_test'" -c "create database erprust_test owner erprust_test"
export FRAPPE_TEST_PG_URL=postgres://erprust_test:erprust_test@localhost:5432/erprust_test
```

Golden test (angka harus identik dengan Python) dibuat ulang dengan skrip di `tools/golden/` memakai sumber `frappe/frappe` dan `frappe/erpnext`; lihat baris "Pemakaian" di tiap skrip.

**CI:** satu run (`0b08fa6`) gagal karena disk runner GitHub penuh, bukan karena tes. `ci.yml` sekarang mematikan debug info dan incremental; run sesudahnya (`b60155c`) lulus. Di lokal, `target/debug` mencapai 44 GB; `cargo clean` aman bila disk sempit.

**Titik lanjut (sesi berakhir 22 Des ~20.20 UTC / 23 Des ~03.20 WIB):**

1. Differential test dokumen transaksi terhadap ERPNext yang berjalan; baru sesudah itu daftarkan crate modul di `erpnext-server`.
2. Sisa bagian yang berstatus `dikerjakan` (catatan per tugas di status.json), terutama Customer/Supplier (kontak, loyalty, limit kredit).
3. Task `-` berikutnya menurut dependensi: Quotation, Request for Quotation, Supplier Quotation, pemetaan `make_*`, master yang butuh Jinja/`safe_eval` (Contract Template, Supplier Scorecard Criteria), Routing, Workstation Type, Warranty Claim.

**Menunggu keputusan pemilik:**

- [ADR-004](keputusan/ADR-004-float-perhitungan.md): perhitungan pajak/total (dan valuasi stok) memakai `f64` dengan pembulatan persis Python.
- FRM-01-003 (frontend). Tugas UI dan FRM-06-004 dilewati.

**Dilewati karena butuh pemilik:** uji dengan database produksi, deploy, dan pengecualian antivirus laptop.

## Tujuan

Menulis ulang ERPNext ke Rust modul demi modul. Langkah ini mengikuti [ADR-001](keputusan/ADR-001-database.md): Rust memakai database yang sama dengan ERPNext, dan skema baru menyusul setelah Python dimatikan. Fase 0 membangun inti framework (`frappe_meta`, `frappe_core`) dan membuktikannya di modul pilot `erp_quality`.

## Yang sudah jadi (terverifikasi)

Verifikasi utama sekarang lewat **CI GitHub Actions** (ubuntu; [ci.yml](../.github/workflows/ci.yml)): fmt, clippy `--all-features -D warnings`, lalu tes di memori dan di PostgreSQL 18 (container sekali pakai). Run terakhir untuk commit `be5866d` (23 Des 2026, gabungan 4 sesi) lulus: **389 tes, 0 gagal** di memori dan di PostgreSQL.

**Bench ERPNext sungguhan** ([bench.yml](../.github/workflows/bench.yml), jalan saat file workflow atau `tools/bench/` berubah, atau manual dengan `gh workflow run bench.yml --repo harihandika/erpnext-rust`, sekitar 25 menit). Workflow ini membuat bench sekali pakai seperti CI ERPNext: `pilot`, Frappe `develop`, ERPNext `d3b730007`, dan site PostgreSQL dari `new-site` dengan password scram. Gunicorn dan worker Python ikut jalan. Lalu `erpnext-server` diuji dengan [smoke.py](../tools/bench/smoke.py) dan [prepare.py](../tools/bench/prepare.py). Run `51081233614` (commit `0759065`, dengan pool koneksi) lulus semua 34 pemeriksaan:
  - Penerusan ke Python berjalan: token API, body POST, error, dan desk.
  - CRUD Quality Goal Rust dan Python di tabel yang sama: tiap pihak membaca dan menyimpan ulang tulisan pihak lain, `get_count` Python melihat tulisan Rust, dan isi `GET` Rust sama dengan Python.
  - Pohon Quality Procedure: `add_node`/`get_children` sama dengan Python, dan nested set konsisten.
  - `creation` mengikuti zona waktu System Settings (`Asia/Jakarta`).
  - Status error sama dengan Python.
  - Scheduler `--scheduler`: job Python yang jatuh tempo diteruskan `BenchForwarder`, dijalankan worker, dan tercatat `Complete`. `sync_jobs` tidak membuat baris ganda.
  - Satu beda tersisa yang diketahui: kolom teks berisi `""` tidak dikirim Rust (struct membaca `""` sebagai null), sedangkan Python mengirim `""`.

Sebelumnya di laptop ini 74 tes lulus di memori dan PostgreSQL 18.7 lokal (`erprust_test`). Tes lokal sekarang terhalang antivirus kantor (lihat Kendala lingkungan).

Isi `frappe_core`:

| Modul `frappe_core` | Isi | Port dari |
|---|---|---|
| `auth` | `validate_auth` (header `token key:secret` dan `Basic`), `validate_api_key_secret` (secret Fernet di `__Auth` dengan `encryption_key` site config, sama dengan Python), `validate_ip_address` (`restrict_ip`, pengecualian 2FA), `client_ip` (X-Forwarded-For hanya dari proxy tepercaya), `encrypt`/`decrypt`, `get_decrypted_password`/`set_encrypted_password` | `frappe/auth.py`, `frappe/utils/password.py`, `frappe/utils/ip_network.py` |
| `conf` | `SiteConfig::load` (`common_site_config.json` ditimpa `site_config.json`), `is_set` dengan truthiness Python, `truthy`, `DbConfig` (`db_*` dengan bawaan dan override `FRAPPE_DB_*` seperti Python) | `frappe/config.py` |
| `context` | `Registry` (meta DocType, variabel naming series, hook permission, job terjadwal, controller untuk `resource`, fungsi whitelist, `enforce_website_user_check`), `Ctx` (store, user, `transaction_with_retry` (ulang 5 kali bila deadlock/lock timeout, seperti `execute_job`), jam, `NumberSettings`, flags, setting permission, `commit`), `Ctx::transaction` bersarang, `transaction_with` (simpan hanya untuk metode HTTP yang mengubah data), `Ctx::with_flags` | `frappe.local`, `frappe.app.sync_database` |
| `store` | trait `Store` (find/`find_for_update` (`select ... for update`), `query`, insert/update/delete/next_series/transaksi, `singles`/`set_singles`, `encrypted_password`/`set_encrypted_password` untuk `__Auth`; `Store: Send`), `MemoryStore`, `test_store` (memori atau PostgreSQL) | `frappe.db` |
| `pg` (fitur `postgres`) | `PgStore`: `Store` untuk PostgreSQL, `PgPool`/`PooledStore` (pool koneksi per site), `connect_site` (dari `DbConfig`: `search_path` ke `db_schema`, isolasi `REPEATABLE READ` seperti Frappe), kolom dari `information_schema`, `tabSingles`, `temp_schema` untuk tes paralel | `frappe/database/postgres` |
| `single` | Single DocType: `get_doc`, `get_value` (cast ala Frappe), `set_value`, `system_setting` (`frappe.get_system_settings`); dipakai pipeline dokumen otomatis, nilai tulisan Python dinormalkan | `database.py` (`get_single_value` dkk.), `document.py` (`update_single`) |
| `site` | `apply_system_settings`: System Settings ke `Ctx` setiap permintaan dan tick (`utc_offset_secs` dari `time_zone` lewat `chrono-tz`, bawaan `Asia/Kolkata`; `NumberSettings`; `PermissionSettings`), `utc_offset`, `number_format_precision` | `frappe/utils/data.py` (`get_system_timezone`, `get_number_format_info`) |
| `defaults` | `get_default`/`set_default`, `get_global`/`set_global` di `tabDefaultValue` | `frappe/defaults.py`, `frappe.db.get_global` |
| `document` | trait `Controller` (17 hook default kosong), `new_doc`, `get`, `insert`, `save`, `submit`, `cancel`, `amend`, `delete`, `has_value_changed`; cek permission dan reset `permlevel` | `frappe/model/document.py` |
| `permissions` | `Perm`, `roles`, `role_permissions` (`if_owner`), `has_permission`, `check`/`check_doc`, User Permission, share, `permlevel_access`, `apply_fieldlevel_read_permissions`, `get_list` tersaring | `frappe/permissions.py`, `share.py`, `database/query.py` |
| `users` | `add_user`, `add_role`, `add_user_permission`, `add_share`; JSON DocType inti di `CORE_DOCTYPE_JSON` | `frappe/core/doctype/*` |
| `scheduler` | `Frequency`, `sync_jobs`, `next_execution`, `Cron` (semantik croniter), `run_pending` + Scheduled Job Log (job Rust diulang bila deadlock), `Forwarder`/`BenchForwarder` untuk job Python, `tick` (`is_scheduler_inactive`, `is_dormant`, `schedule_jobs_based_on_activity`, `disabled_apps`), `set_scheduler_enabled`, `SchedulerSettings::load`, `sleep_duration`, `tick_secs`, `tick_site` (koneksi baru + setting site), `run_loop` (`start_scheduler` untuk satu site) | `frappe/utils/scheduler.py`, `scheduled_job_type.py`, `frappe/apps.py` |
| `method` | `Method` (`@frappe.whitelist`: `allow_guest`, `xss_safe`, `allow_website_user`, `methods`), `execute` (cek seperti `execute_cmd`/`is_whitelisted`), `parse_args` (argumen bertipe, konversi longgar ala pydantic, `FrappeTypeError`) | `frappe/__init__.py`, `frappe/handler.py`, `frappe/utils/typing_validations.py` |
| `nestedset` | pohon `lft`/`rgt`: `on_update`, `on_trash`, `validate_parent`, `ancestors_of`, `descendants_of`, `rebuild_tree`, `make_tree_args` | `frappe/utils/nestedset.py`, `frappe/desk/treeview.py` |
| `naming` | field:, naming_series:, format:, ekspresi `#`, Prompt, hash, amend `NAMA-1` | `frappe/model/naming.py` |
| `validate` | mandatory, Link/Dynamic Link, Select, fetch_from, non_negative, panjang, allow_on_submit | `base_document.py` |
| `num` | `rounded` (3 metode), `flt`, `cint`, presisi field | `frappe/utils/data.py` |
| `query` | `get_all`, `get_list` (permission, halaman dipotong setelah saringan), `get_value`/`get_values`, `exists`, `count`; `Filter` dengan operator Frappe dan aturan `IFNULL` (`db_query_compat`), `or_filters`, alias `field as x`, urutan bawaan DocType. `Store::query` (memori: `run_in_memory`; PostgreSQL: SQL) | `frappe/database/query.py`, `operator_map.py`, `frappe/__init__.py` (`get_list`/`get_all`) |
| `resource` | CRUD generik per DocType yang controllernya didaftarkan (`Registry::controller`): `read_doc`, `create_doc`, `update_doc`, `delete_doc`, `list_docs` + `ListArgs::from_form` (fields, filters/or_filters, order_by, limit, as_dict) lewat `query::get_list`; hasil disaring `permlevel` | `frappe/api/v1.py`, `frappe/client.py` |
| `schema` | `create_table(dt, Dialect)`, `series_table`, `singles_table`, `auth_table` untuk MariaDB dan PostgreSQL; `alter_table` (Postgres): kolom baru, tipe dengan `USING`, default, index, unique; dijalankan `PgStore::sync_table`/`sync_registry` | `frappe/database/{mariadb,postgres}/schema.py`, `frappe/database/schema.py` (`DBTable.sync`) |

Crate `frappe_http` (axum 0.8): `router` untuk `/api/resource` (hasil `{"data": ...}`, delete 202 `"ok"`) dan `/api/method/<path>` (hasil `{"message": ...}`, `{}` bila kosong), keduanya juga di bawah `/api/v1`, `make_form_dict` (body JSON, atau query lalu form), `serve`, `error_response` dengan format Frappe v1 (`exc_type`, `_server_messages`; error 5xx tanpa pesan internal), trait `Database` (satu store per permintaan), `SharedStore` (satu store bergantian untuk tes dan pengembangan), `serve_with_shutdown`, dan `App::with_upstream` (DocType tanpa controller Rust, fungsi yang tidak didaftarkan, `run_method`, dan rute lain diteruskan ke gunicorn Python dengan `Host` asli dan `X-Forwarded-For`; 502 bila Python tidak bisa dihubungi). Setiap permintaan: `spawn_blocking`, `validate_auth`, setting site dari System Settings, lalu satu transaksi yang disimpan hanya untuk POST/PUT/DELETE (GET dibatalkan, seperti `sync_database`).

Crate `erpnext_server` (binary `erpnext-server`): satu site per proses, dijalankan dari folder `frappe-bench/sites` seperti gunicorn. Site dari `--site`, `default_site`, atau `currentsite.txt`; koneksi PostgreSQL dari pool `PgPool` (`--db-pool`, bawaan 16; dicek sekali saat start); `--upstream http://127.0.0.1:8000` untuk Python; `--scheduler` menjalankan `scheduler::run_loop` di thread sendiri dengan `BenchForwarder` (`--bench-dir`, bawaan induk folder sites); berhenti rapi pada Ctrl+C/SIGTERM. Alamat bawaan `127.0.0.1:8001`. Contoh dari folder `sites` (setelah `cargo build --release -p erpnext-server`):

```powershell
..\..\erpnext-rust\target\release\erpnext-server.exe --site erp.local --upstream http://127.0.0.1:8000
```

Bukti di tes:

- [pipeline.rs](../crates/erp_quality/tests/pipeline.rs): urutan hook sama dengan Frappe, rollback, konflik `modified`, dan User Permission pada pohon.
- [ported_python.rs](../crates/erp_quality/tests/ported_python.rs): 24 tes Python Quality yang diport, termasuk pohon Quality Procedure dan bagian permission (`as_user`).
- [submittable.rs](../crates/frappe_core/tests/submittable.rs): siklus submit, cancel, dan amend.
- [scheduler.rs](../crates/erp_quality/tests/scheduler.rs): job review Quality lewat scheduler (offset site, sekali sehari, log), job gagal di-rollback, job `stopped` dilewati, dan job Python diteruskan sekali per tick (dilewati bila proses bench sebelumnya belum selesai).
- [singles.rs](../crates/frappe_core/tests/singles.rs): port tes Single dari `test_db.py` dan `test_document.py` (load, simpan pertama, konflik, permission, field virtual, cast `get_single_value`) dan nilai yang ditulis Python (`true`, waktu tanpa mikrodetik, custom field tetap ada).
- [scheduler_status.rs](../crates/frappe_core/tests/scheduler_status.rs): port `test_is_dormant` dan `test_once_a_day_for_dormant`, scheduler tidak aktif karena site config atau `enable_scheduler`, default global, dan `tick` yang melewati job app di `disabled_apps`.
- [api_auth.rs](../crates/frappe_core/tests/api_auth.rs): token dan Basic, secret salah, key tidak dikenal, user nonaktif, `restrict_ip` (IPv4/IPv6) dengan pengecualian 2FA, `encryption_key` lain. Vektor uji spesifikasi Fernet ada di tes unit `auth`.
- [locking.rs (frappe_core)](../crates/frappe_core/tests/locking.rs): retry hanya untuk deadlock/lock timeout (jeda 1..5 detik, tidak diulang di transaksi bertingkat); di PostgreSQL: `for update nowait` gagal `QueryTimeoutError`, `skip locked` melewati baris terkunci, deadlock nyata dua koneksi terdeteksi sebagai `QueryDeadlockError`.
- [locking.rs (erp_quality)](../crates/erp_quality/tests/locking.rs): dua koneksi menyimpan Quality Goal yang sama; yang kedua menunggu kunci lalu ditolak `TimestampMismatchError` (READ COMMITTED), atau gagal serialisasi lalu diulang dan ditolak (REPEATABLE READ). Simpan pertama yang tersimpan.
- [query_api.rs](../crates/frappe_core/tests/query_api.rs): 24 kasus filter (IFNULL, like/not like, in, between, is set), urutan NULL, paging, or_filters, alias, get_value/exists/count, dan get_list yang memotong halaman setelah hook permission. Berjalan di memori dan PostgreSQL dengan hasil sama.
- [resource_api.rs](../crates/frappe_core/tests/resource_api.rs): CRUD generik, field `permlevel` 1 hilang dari hasil baca dan list (juga baris anak) tetapi tidak terhapus saat user lain menyimpan, Guest ditolak, list (fields, filter dict/list, order_by, limit, as_dict).
- [methods.rs](../crates/frappe_core/tests/methods.rs): aturan whitelist (Method not found, app nonaktif, Website User, Guest, sanitasi, `xss_safe`, metode HTTP, `flags`/`ignore_permissions` dibuang) dan transaksi per metode HTTP. Konversi tipe dan pesan `FrappeTypeError` ada di tes unit `method`.
- [site_settings.rs](../crates/frappe_core/tests/site_settings.rs): System Settings ke `Ctx` (zona waktu termasuk DST, presisi, rounding, strict user permission) dan `connect_site` ke PostgreSQL CI dengan `db_*` site config (isolasi dan `search_path` dicek). `DbConfig`, `run_loop`, dan argumen `erpnext-server` diuji di tes unit.
- [resource_http.rs](../crates/frappe_http/tests/resource_http.rs): CRUD Quality Goal lewat HTTP, `data` form-urlencoded, error 400/401/403/404/409/417 dengan isi seperti Frappe, X-Forwarded-For palsu dari peer publik diabaikan, `/api/method` (query, JSON, form, `{}`, `FrappeTypeError`, `DataError`, GET dibatalkan, POST disimpan), pohon Quality Procedure (`add_node`, `get_children`), dan penerusan ke server Python palsu (metode, path, query, body, `Host`, `X-Forwarded-For`, rute yang sudah diport tetap di Rust, 502 bila Python mati).
- [permissions.rs](../crates/frappe_core/tests/permissions.rs): role dan `if_owner`, User Permission (Link, baris anak, strict), share, `permlevel`, dan pesan error yang sama dengan Frappe.

Status per tugas ada di [status.json](rencana-kerja/status.json). Setelah mengubahnya, jalankan `python -I tools\gen_plan.py`.

## Belum diuji / asumsi

- **Tes PostgreSQL berjalan otomatis bila `FRAPPE_TEST_PG_URL` ada** (lokal: variabel pengguna dari `tools\setup_test_pg.ps1`; CI: di-set di `ci.yml`).
  - Tiap tes memakai skema sementara `frappe_test_*` yang dihapus setelah selesai.
  - Tanpa variabel itu, tes memakai memori.
  - Buka terminal baru setelah variabel diubah.
- Temuan dari PostgreSQL: dokumen yang dibaca membawa kolom opsional bernilai NULL. Sekarang `from_row` membuang nilai NULL, sehingga dokumen sama persis di semua store.
- DDL MariaDB belum pernah dijalankan; MariaDB `Store` belum ada.
- **Permission (FRM-05)**: token API dan saring `permlevel` saat baca sudah ada. Belum ada login dengan password, sesi (`sid` disimpan Python di Redis), hashing password, OAuth, `auth_hooks`, dan log kegagalan ke Activity Log. Syarat list dievaluasi per baris, belum di SQL.
- **API HTTP (FRM-06-001, FRM-06-002)**:
  - `erpnext-server` sudah diuji di bench ERPNext sekali pakai di CI (lihat atas). Yang belum diuji:
    - nginx di depan Rust;
    - salinan database produksi dengan data dan custom field;
    - beban banyak permintaan bersamaan;
    - bench klasik (`bench` CLI). CI memakai `pilot` dengan skrip `bench` pengganti.
  - Pool koneksi `PgPool` (beda dengan Frappe, yang membuka koneksi baru setiap permintaan):
    - Cache kolom dikosongkan setiap kali koneksi diambil, jadi custom field baru langsung terlihat.
    - Transaksi yang tertinggal di-rollback saat koneksi kembali.
    - Koneksi yang menganggur lebih dari 5 menit atau putus dibuang.
    - Bila pool penuh, permintaan menunggu sampai 30 detik, lalu gagal dengan error database.
    - Koneksi Python (gunicorn, worker) tetap terpisah, jadi `max_connections` PostgreSQL harus cukup untuk keduanya.
  - Locking (FRM-03-006) belum: kunci file dokumen (`doc.lock()`/`DocumentLockedError` untuk `queue_action`), `for update` untuk Single (`tabSingles`), retry di permintaan HTTP (Frappe juga tidak mengulang), `MemoryStore` tanpa kunci (satu thread).
  - Query (FRM-03-003) belum: `timespan`/`previous`/`next`, `descendants of`/`ancestors of`, filter bertingkat, field tabel anak/link (`items.qty`), `group_by`, `distinct`, fungsi SQL (`count(name)`). Urutan teks di `MemoryStore` per byte, di PostgreSQL menurut collation. Bila ada saringan permission per baris, `get_list` membaca semua baris yang cocok lalu memotong di Rust (belum diterjemahkan ke SQL).
  - Sinkron skema (`sync_table`) tidak dijalankan otomatis oleh `erpnext-server`: di database bersama skema milik `bench migrate` (ADR-001). Belum: perubahan nullability, primary key UUID, cek varchar yang mengecil, versi MariaDB.
  - Hanya PostgreSQL tanpa TLS. MariaDB `Store` belum ada; `db_type` lain ditolak saat start.
  - Satu site per proses; multi-tenant berdasarkan header `Host` belum ada. Websocket (`socket.io`) tetap diarahkan nginx ke Node, tidak lewat proxy Rust.
  - Zona waktu: Rust menulis waktu dalam `time_zone` System Settings (bawaan `Asia/Kolkata` seperti Frappe), dihitung per permintaan dengan DST.
  - Token yang dibuat di ERPNext Python seharusnya berlaku di Rust (Fernet sama), tetapi belum dicoba dengan `encryption_key` dan `__Auth` dari site sungguhan.
  - List: filter hanya `=`, `order_by` hanya kolom, pengurutan dan `limit` di memori (Store belum punya `order_by`/`limit`).
  - DocType tanpa controller Rust mendapat 404. Reverse proxy yang meneruskannya ke Python belum diatur.
  - Belum: `/api/v2`, `run_method`/`run_doc_method`, `expand_links`, child table langsung, mask field, body `multipart/form-data`.
  - `/api/method`: belum ada hook `override_whitelisted_methods`, API Server Script, rate limit, dan judul pesan "Method Not Allowed". Sanitasi argumen Guest lebih ketat dari `sanitize_html_payload` (semua tag di-escape). Fungsi yang belum diport ke Rust mendapat "Method not found" (417), belum diteruskan ke Python.
  - `add_node` Quality Procedure selalu membuat Quality Procedure (Python memakai `doctype` dari form).
  - Driver `postgres` sinkron panik bila dipakai atau di-drop di thread async. Semua akses store harus lewat `spawn_blocking`, termasuk saat membuang `App`/`SharedStore` yang memegang `PgStore`.
- `users::add_*` menulis baris langsung tanpa controller User/User Permission (validasi duplikat default dan sebagainya belum ada).
- `ignore_permissions` berlaku untuk seluruh `Ctx`, jadi simpan bertingkat di hook ikut dilewati. Di Python flag ini per dokumen.
- Belum ada di pipeline: naming autoincrement/UUID/Document Naming Rule.
- Laporan Review belum diport (kerangka Script Report FRM-08-001 sudah ada).
- Single DocType belum punya cache nilai per request (`frappe.db.value_cache`), dan Single tidak bisa dihapus lewat `document::delete`.
- **Scheduler: Rust satu-satunya scheduler** ([ADR-003](keputusan/ADR-003-scheduler-transisi.md), diterima). Proses `bench schedule` Python dimatikan, dan job Python diteruskan lewat `BenchForwarder`.
  - Satu putaran per site memakai `scheduler::tick`; `run_pending` saja tidak mengecek scheduler aktif.
  - Proses loop ada (`erpnext-server --scheduler`, `scheduler::run_loop`). Belum ada antrian untuk job Rust (FRM-07-001): job Rust berjalan langsung di thread scheduler. Jangan menyalakan `--scheduler` selama `bench schedule` Python masih jalan.
  - Beda dengan Frappe: `is_dormant` dan `schedule_jobs_based_on_activity` tidak di-cache satu jam, dan keduanya membaca seluruh tabel User/Scheduled Job Log (Store belum punya `order_by`/`limit`). Cek dorman hanya aktif untuk site Frappe Cloud.
  - `BenchForwarder` dan `SchedulerSettings::load` sudah diuji di bench CI dengan `bench execute` (lewat skrip pengganti untuk `pilot`).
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

1. Sambungkan controller `erp_transactions` ke dokumen di crate modul: Sales/Purchase Invoice, Sales/Purchase Order, Delivery Note, Purchase Receipt, Stock Entry (validasi, `set_missing_values`, Pricing Rule, GL persediaan), lalu cek anggaran, jadwal pembayaran dari Order, dan `update_stock` di invoice.
2. Fungsi inti yang diminta sesi modul: `run_doc_method`, `msgprint`, nama baris anak untuk kolom bigint, Communication/Email Template.
3. Stock: Serial and Batch Bundle (STK-05-011), Putaway Rule, `reserved_qty`/`ordered_qty` di Bin.
4. Selling dan Buying (Quotation, Supplier Quotation, retur) setelah langkah 1; lalu Manufacturing dan Subcontracting.
5. Differential test ujung ke ujung (FRM-11-001) di bench ERPNext dan Rust: GL, SLE, outstanding.
6. Uji `erpnext-server` di salinan database produksi (butuh pemilik), dan keputusan frontend (FRM-01-003).
