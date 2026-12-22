# 00. Frappe Framework (`frappe_core`)

Pengganti framework Frappe. Semua modul ERP bergantung pada paket ini, jadi dikerjakan di fase 0. Latar belakang ada di [../00-frappe-framework.md](../00-frappe-framework.md).

**Jumlah tugas:** 46  
**Selesai:** 28 tugas, 115 dari 217 poin  
**Total poin relatif:** 217  
**Sebaran ukuran:** S 4, M 27, L 14, XL 1

| Paket | Nama | Tugas | Poin |
|---|---|---|---|
| FRM-01 | Fondasi proyek | 3 | 7 |
| FRM-02 | Metadata dan model | 5 | 25 |
| FRM-03 | Database dan persistensi | 6 | 26 |
| FRM-04 | Siklus dokumen | 5 | 20 |
| FRM-05 | Permission dan pengguna | 4 | 22 |
| FRM-06 | API | 4 | 29 |
| FRM-07 | Job, scheduler, realtime | 3 | 14 |
| FRM-08 | Laporan, cetak, email | 3 | 24 |
| FRM-09 | Fitur kolaborasi dan utilitas | 6 | 23 |
| FRM-10 | DocType bawaan Frappe | 4 | 8 |
| FRM-11 | Pengujian dan migrasi | 3 | 19 |

## FRM-01 Fondasi proyek

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| FRM-01-001 | selesai | Workspace Cargo, CI (fmt, clippy, test), konvensi error dan logging | M | 0 | `frappe_core` | - | Workspace (edition 2024, lint workspace), rust-toolchain, rustfmt, CI GitHub Actions (fmt, clippy -D warnings, test), frappe_core::Error dan frappe_core::log... |
| FRM-01-002 | selesai | Konfigurasi site/tenant (satu site = satu database), secrets, environment | M | 0 | `frappe_core` | FRM-01-001 | frappe_core::conf: SiteConfig (common_site_config + site_config), DbConfig dengan override FRAPPE_DB_* seperti Python, encryption_key untuk secret; satu site... |
| FRM-01-003 | menunggu | Keputusan arsitektur tertulis: strategi migrasi, codegen vs runtime, frontend (lihat README) | S | 0 | `frappe_core` | - | Database diputuskan (docs/keputusan/ADR-001-database.md): DB bersama dulu, skema baru menyusul. Frontend (API Frappe vs UI baru) belum diputuskan. |

## FRM-02 Metadata dan model

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| FRM-02-001 | selesai | Parser JSON DocType: field, tipe, opsi, permission, flag (istable, issingle, is_tree, is_submittable) | M | 0 | `frappe_core` | FRM-01-001 | frappe_meta::DocType/DocField/DocPerm; diuji terhadap 537 DocType ERPNext asli. |
| FRM-02-002 | selesai | Codegen struct Rust + child table dari JSON DocType (build script) | L | 0 | `frappe_core` | FRM-02-001 | frappe_meta::codegen + run_build_script; kode untuk 537 DocType lolos parse syn. Struct punya field `extra` (custom field) dan konstanta DOCTYPE_JSON. |
| FRM-02-003 | selesai | Tipe field: Data, Link, Dynamic Link, Select, Currency, Float, Int, Check, Date, Datetime, Text, JSON, Table, Attach | M | 0 | `frappe_core` | FRM-02-001 | frappe_meta::FieldType (46 tipe, dicocokkan dengan frappe/model/__init__.py) dan serde helper nilai gaya Frappe. |
| FRM-02-004 | selesai | Custom Field dan Property Setter (perubahan DocType saat runtime) | L | 0 | `frappe_core` | FRM-02-002, FRM-03-001 | frappe_core::custom: DocType Custom Field dan Property Setter beserta controllernya, custom::apply membuat registri tersesuaikan (dipakai frappe_http per per... |
| FRM-02-005 | selesai | Aritmetika uang dan presisi: port flt(), cint(), aturan precision per field/mata uang (rust_decimal) | M | 0 | `frappe_core` | - | frappe_core::num: rounded (Banker's legacy/Banker's/Commercial), flt, cint, NumberSettings::precision sesuai frappe/utils/data.py. |

## FRM-03 Database dan persistensi

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| FRM-03-001 | dikerjakan | Lapisan database (sqlx) untuk MariaDB dan PostgreSQL, transaksi, pool koneksi | L | 0 | `frappe_core` | FRM-01-001 | frappe_core::pg::PgStore (fitur `postgres`, driver sinkron sesuai ADR-002): CRUD, transaksi, tabSeries, kolom dari information_schema. 22 Des 2026: 61 tes wo... |
| FRM-03-002 | dikerjakan | Pembuatan/sinkronisasi tabel tab<DocType> dan kolom standar (name, owner, creation, modified, docstatus, idx, parent*) | L | 0 | `frappe_core` | FRM-02-002, FRM-03-001 | frappe_core::schema: DDL MariaDB dan PostgreSQL sama dengan frappe/database/{mariadb,postgres}/schema.py (tipe kolom, kolom standar/anak, index, nama index P... |
| FRM-03-003 | selesai | Query builder generik: get_all, get_value, get_list dengan filter, urutan, paging | M | 0 | `frappe_core` | FRM-03-001 | frappe_core::query: get_all/get_list/get_value/get_values/exists/count, Filter dengan operator Frappe (=, !=, <, >, <=, >=, like/ILIKE, not like, in, not in,... |
| FRM-03-004 | dikerjakan | Single DocType (settings) dan cache nilai | S | 0 | `frappe_core` | FRM-03-002 | Store::singles/set_singles (MemoryStore, PgStore tabSingles), frappe_core::single (get_doc, get_value dengan cast ala Frappe, set_value), pipeline dokumen me... |
| FRM-03-005 | selesai | Nested set untuk DocType pohon (lft/rgt, rebuild, pindah node) | M | 0 | `frappe_core` | FRM-03-002 | frappe_core::nestedset: update_nsm (tambah/pindah node, algoritma sama dengan nestedset.py), on_update/on_trash/validate_parent/validate_ledger, ancestors_of... |
| FRM-03-006 | selesai | Locking baris dan penanganan konkurensi (for update, retry deadlock) | M | 0 | `frappe_core` | FRM-03-001 | Store::find_for_update (PgStore select ... for update) dipakai saat simpan dan hapus dokumen (load_doc_before_save/delete_doc for_update); ListQuery/StoreQue... |

## FRM-04 Siklus dokumen

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| FRM-04-001 | selesai | Trait DocController dengan hook validate, before_save, on_update, on_submit, on_cancel, on_trash, dll. | M | 0 | `frappe_core` | FRM-02-002 | frappe_core::document::Controller: 17 hook default kosong, urutan sama dengan frappe/model/document.py (diuji). |
| FRM-04-002 | selesai | Pipeline insert/save/submit/cancel/amend/delete dalam satu transaksi DB | L | 0 | `frappe_core` | FRM-04-001, FRM-03-002 | insert/save/submit/cancel/amend/delete dalam satu transaksi, cek timestamp, sinkron tabel anak; permission (FRM-05) dicek; diuji di memori dan PostgreSQL. Be... |
| FRM-04-003 | selesai | Validasi generik: mandatory, Link ada, Select valid, fetch_from, allow_on_submit, unique | M | 0 | `frappe_core` | FRM-04-002 | frappe_core::validate: mandatory, Link/Dynamic Link + dokumen batal, Select, fetch_from, non_negative, panjang, allow_on_submit. Belum: unique (dibebankan ke... |
| FRM-04-004 | selesai | Naming: naming series (tabSeries), autoname field/hash/format, amend NAMA-1 | M | 0 | `frappe_core` | FRM-04-002, FRM-03-006 | frappe_core::naming: field:, naming_series:, format:, ekspresi #, Prompt, hash, amend NAMA-1, Single, variabel series dari registri (FY/ABBR dst. didaftarkan... |
| FRM-04-005 | selesai | Event bus doc_events (hook lintas modul) dan registri hook per app | M | 0 | `frappe_core` | FRM-04-001 | Registry::doc_event(doctype atau *, DocEvent, handler) dijalankan sesudah method controller dengan urutan Frappe (DocType lalu *); Registry::ignore_links_on_... |

## FRM-05 Permission dan pengguna

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| FRM-05-001 | selesai | User, Role, sesi login, token API, password hashing | L | 0 | `frappe_core` | FRM-03-002 | frappe_core::users: DocType inti (User, User Type, Role, Has Role, User Permission, DocShare; subset field Frappe), add_user (user_type dari desk_access role... |
| FRM-05-002 | selesai | Role permission per DocType (read/write/create/submit/cancel/amend/report/export/print/share) | M | 0 | `frappe_core` | FRM-05-001, FRM-02-001 | frappe_core::permissions: Perm, role_permissions (termasuk if_owner), has_permission level DocType dan dokumen, child table lewat induk, check/check_doc; dic... |
| FRM-05-003 | selesai | User Permission (pembatasan record) dan filter permission_query_conditions/has_permission | L | 0 | `frappe_core` | FRM-05-002, FRM-03-003 | user_permissions (turunan pohon kecuali hide_descendants), has_user_permission (dokumen, Link, baris anak, strict), get_list dengan syarat add_permission_con... |
| FRM-05-004 | dikerjakan | Permission level per field (permlevel) dan share dokumen | M | 0 | `frappe_core` | FRM-05-002 | Reset field permlevel > 0 saat insert/save (validate_higher_perm_levels), permlevel_access, share (users::add_share, hak read/write/submit/share, everyone, d... |

## FRM-06 API

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| FRM-06-001 | dikerjakan | Server HTTP (axum): /api/resource/<DocType> CRUD generik | M | 0 | `frappe_core` | FRM-04-002, FRM-05-002 | Crate frappe_http (axum 0.8): /api/resource dan /api/v1/resource list/create/read/update/delete seperti frappe/api/v1.py, error format v1 (exc_type, _server_... |
| FRM-06-002 | dikerjakan | /api/method/<path>: registri fungsi whitelist dengan tipe argumen | M | 0 | `frappe_core` | FRM-06-001 | frappe_core::method: Registry::whitelist(path, Method::new(f)) dengan allow_guest, xss_safe, allow_website_user, methods (GET menambah QUERY); execute sepert... |
| FRM-06-003 | selesai | Query pencarian Link field (search_link) dan registri query kustom | M | 0 | `frappe_core` | FRM-06-002 | frappe_core::search: search_link/search_widget (field pencarian, filter, enabled/disabled, relevansi, label judul, ignore_user_permissions tervalidasi), Regi... |
| FRM-06-004 | - | Kompatibilitas API desk Frappe (frappe.client, frappe.desk.*) bila memilih UI lama | XL | 0 | `frappe_core` | FRM-06-002 | - |

## FRM-07 Job, scheduler, realtime

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| FRM-07-001 | selesai | Antrian job latar belakang persisten (enqueue, retry, timeout, antrian short/long) | L | 0 | `frappe_core` | FRM-03-001 | frappe_core::queue: antrian persisten di DocType tambahan Rust Job (queue short/default/long, args, dedup job_id, retry berjeda, timeout/recover, for update ... |
| FRM-07-002 | selesai | Scheduler cron (all, hourly, daily, weekly, monthly, versi _long, cron kustom) | M | 0 | `frappe_core` | FRM-07-001 | frappe_core::scheduler: Registry::scheduler_event, sync_jobs (tanpa hapus baris Python), next_execution sama dengan Frappe (CRON_MAP, offset Maintenance sha1... |
| FRM-07-003 | - | Realtime (WebSocket) untuk notifikasi dan progress | M | 0 | `frappe_core` | FRM-06-001 | - |

## FRM-08 Laporan, cetak, email

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| FRM-08-001 | selesai | Kerangka laporan: Script Report, Query Report, Report Builder; filter dan ekspor | L | 0 | `frappe_core` | FRM-06-002, FRM-03-003 | frappe_core::report: registri Script Report (kolom, data, filter), role dan permission report, saringan User Permission kolom Link, baris total, ekspor CSV (... |
| FRM-08-002 | - | Print Format (template HTML) dan render PDF, Letter Head, Print Heading | L | 0 | `frappe_core` | FRM-06-001 | - |
| FRM-08-003 | - | Email keluar/masuk, Email Template, Notification, Email Account | L | 0 | `frappe_core` | FRM-07-001 | - |

## FRM-09 Fitur kolaborasi dan utilitas

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| FRM-09-001 | selesai | Version (riwayat perubahan field), Comment, Activity log | M | 0 | `frappe_core` | FRM-04-002 | Version log (frappe_core::version), Comment (frappe_core::collab::add_comment, cache _comments, sanitasi HTML ketat; rename menambah komentar Edit), DocType ... |
| FRM-09-002 | dikerjakan | Assignment (ToDo), Tag, Auto Repeat (dokumen berulang) | M | 0 | `frappe_core` | FRM-04-002, FRM-07-002 | Penugasan ToDo (assign/close/cancel seperti assign_to.py, _assign, komentar Assigned, share otomatis) dan Tag (add_tag/remove_tag, _user_tags, Tag Link) di f... |
| FRM-09-003 | selesai | File attachment dan penyimpanan file | M | 0 | `frappe_core` | FRM-06-001 | frappe_core::files: DocType File, unggah ke public/private files (nama aman, dedup content_hash, ukuran dan jumlah lampiran maksimum, konten aktif publik dib... |
| FRM-09-004 | dikerjakan | Data Import/Export (CSV/Excel) generik per DocType | L | 0 | `frappe_core` | FRM-04-002 | frappe_core::data_exchange: impor (dokumen baru) dan ekspor CSV dengan baris anak, permission; tests/data_exchange.rs (memory+PG). Belum: Excel, update, subm... |
| FRM-09-005 | selesai | Rename dokumen dan pembaruan semua Link yang merujuk | M | 0 | `frappe_core` | FRM-04-002 | frappe_core::rename::rename (rename dan merge): cek seperti validate_rename, hook before_rename/after_rename, pembaruan Link (Single dan baris anak), Dynamic... |
| FRM-09-006 | dikerjakan | Terjemahan dan format angka/tanggal/mata uang per pengguna | M | 0 | `frappe_core` | - | frappe_core::format: fmt_money (semua format angka, currency, hide_currency_symbol), money_in_words dan in_words (Inggris, lakh/crore), golden test dari kode... |

## FRM-10 DocType bawaan Frappe

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| FRM-10-001 | selesai | DocType bawaan: Currency, Country, Language, Gender, Salutation | S | 0 | `frappe_core` | FRM-04-002 | frappe_core::doctypes (codegen dari JSON frappe/frappe) + builtin::register: Currency, Country (kode ISO alpha-2), Language (regex, default pengguna), Gender... |
| FRM-10-002 | selesai | DocType bawaan: Address, Contact, Dynamic Link (relasi ke Customer/Supplier/Lead) | M | 0 | `frappe_core` | FRM-04-002 | Address (autoname, link dari kontak pemilik, alamat utama/pengiriman tunggal), Contact (nama lengkap, email/telepon utama, tautan User, kontak utama tunggal)... |
| FRM-10-003 | selesai | DocType bawaan: UTM Campaign/Source/Medium, Module Def, Error Log, Event | S | 0 | `frappe_core` | FRM-04-002 | UTM Campaign/Source/Medium, Module Def, Error Log, Event (validate). Belum: komunikasi/pengulangan/sinkron Google Event, validate_placement Module Def. |
| FRM-10-004 | - | Boot, startup, domains, dan konfigurasi app (port erpnext/startup, domains, config, hooks.py) | M | 0 | `frappe_core` | FRM-04-005 | - |

## FRM-11 Pengujian dan migrasi

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| FRM-11-001 | dikerjakan | Harness differential test: jalankan skenario yang sama di ERPNext Python dan Rust, bandingkan GL/SLE/total | L | 0 | `frappe_core` | FRM-03-002 | tools/golden/frappe_stub.py menjalankan fungsi Python Frappe/ERPNext asli (lewat AST, frappe tiruan) untuk membuat golden test; dipakai money.py. Belum: perb... |
| FRM-11-002 | - | Data uji dan fixture standar (Company, Item, Customer, Supplier) untuk semua modul | M | 0 | `frappe_core` | FRM-11-001 | - |
| FRM-11-003 | - | Migrasi data dari database ERPNext yang ada (bila memilih skema baru) atau verifikasi kompatibilitas skema | L | 0 | `frappe_core` | FRM-03-002 | - |
