# Rencana kerja rewrite ERPNext ke Rust

Rencana ini dibangkitkan dari kode ERPNext (`tools/collect_tasks.py` lalu `tools/gen_plan.py`). Setiap DocType, laporan, fungsi pemetaan, job terjadwal, dan file logika inti menjadi tugas sendiri.

## Struktur

```
Fase (0-5)
└── Modul (00 Frappe, 01 transaksi bersama, M01-M21)
    └── Paket kerja (mis. ACC-05 Dokumen transaksi)
        └── Tugas (mis. ACC-05-012 Transaksi: Sales Invoice)
```

- **ID tugas:** `<kode modul>-<paket>-<nomor>`. Kode modul ada di tabel di bawah.
- **Fase** mengikuti crate tempat tugas itu berada, bukan modul asalnya. Contohnya Customer ada di modul Selling, tapi masuk crate `erp_party` di fase 2.
- **Ukuran** berdasarkan jumlah baris Python yang harus diport (controller ditambah sepertiga baris tes): S sampai 150 baris, M sampai 600, L sampai 1.500, XL di atasnya. Poin relatif: S=1, M=3, L=8, XL=20. Poin hanya untuk membandingkan besar pekerjaan, bukan estimasi jam.
- **Bergantung pada** berisi ID tugas yang harus selesai lebih dulu.
- **Kriteria selesai** ada per paket kerja di setiap file, dan per tugas di CSV.

## Paket kerja standar per modul

| Paket | Nama | Kriteria selesai |
|---|---|---|
| 01 | Model dan skema | Struct Rust dibangkitkan dari JSON DocType (termasuk child table); tabel kompatibel dengan skema `tab<DocType>`; round-trip baca/tulis lulus. |
| 02 | Master data | Validasi, naming, default, dan permission sama dengan Python; hook controller diport; tes Python DocType ini diport dan lulus. |
| 03 | Settings | Nilai default dan validasi sama dengan Python; dibaca lewat API settings `frappe_core`. |
| 04 | Logika inti (engine) | Fungsi publik diport dengan unit test; untuk perhitungan uang/stok ada golden test yang dibandingkan dengan output Python. |
| 05 | Dokumen transaksi | Siklus Draft -> Submit -> Cancel -> Amend berjalan; posting GL/stok (bila ada) identik dengan Python pada data uji (differential test); status dokumen sumber ikut ter-update; tes Python diport dan lulus. |
| 06 | Pemetaan antar dokumen | Pemetaan berbasis metadata (dokumen generik), tanpa dependensi crate ke modul sumber; hasil sama dengan `get_mapped_doc` Python untuk data uji. |
| 07 | Laporan | Filter, kolom, dan total sama dengan laporan Python pada data uji yang sama. |
| 08 | Job terjadwal dan event | Terdaftar di scheduler/event bus `frappe_core`; idempoten bila diulang; dicatat di log job. |
| 09 | Endpoint API | Kontrak request/response terdokumentasi; permission dicek; tes API lulus. |
| 10 | UI (bergantung keputusan frontend) | Form/list berfungsi setara dengan JS lama sesuai keputusan frontend. |
| 11 | Uji integrasi dan penerimaan modul | Alur bisnis utama modul berjalan ujung ke ujung di Rust dan hasilnya cocok dengan ERPNext Python. |

## Ringkasan per fase

| Fase | Crate | Tugas | Selesai | Poin | Poin selesai |
|---|---|---|---|---|---|
| 0 | `erp_quality`, `frappe_core` | 68 | 37 | 243 | 124 |
| 1 | `erp_accounts_core`, `erp_setup`, `erp_stock_core` | 321 | 43 | 873 | 77 |
| 2 | `erp_crm`, `erp_party`, `erp_transactions` | 130 | 6 | 424 | 8 |
| 3 | `erp_accounts`, `erp_buying`, `erp_selling`, `erp_stock` | 559 | 7 | 1889 | 47 |
| 4 | `erp_assets`, `erp_manufacturing`, `erp_projects`, `erp_subcontracting` | 301 | 4 | 972 | 17 |
| 5 | `erp_bulk_transaction`, `erp_communication`, `erp_edi`, `erp_integrations`, `erp_maintenance`, `erp_portal`, `erp_regional`, `erp_support`, `erp_telephony`, `erp_utilities` | 138 | 11 | 253 | 13 |
| **Total** | | **1517** | **108** | **4654** | **286** |

## Progres

Status tugas dicatat di [`status.json`](status.json) (nilai: `selesai`, `dikerjakan`, `menunggu keputusan`), lalu jalankan `python -I tools\gen_plan.py` untuk memperbarui tabel dan CSV.

| ID | Status | Tanggal | Tugas | Catatan |
|---|---|---|---|---|
| ACC-01-001 | selesai | 2026-12-22 | Model 98 DocType (45 child table) untuk `erp_accounts_core` | erp_accounts_core: struct 98 DocType dibangkitkan; tabel PostgreSQL dan round-trip semua DocType non-Single lulus. Penamaan autoincrement belum didukung pipeline. |
| ACC-01-002 | selesai | 2026-12-22 | Model 1 DocType (1 child table) untuk `erp_setup` | Struct dibangkitkan di crates/erp_setup/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| ACC-01-003 | selesai | 2026-12-22 | Model 2 DocType (2 child table) untuk `erp_party` | Struct dibangkitkan di crates/erp_party/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| ACC-01-004 | selesai | 2026-12-22 | Model 85 DocType (47 child table) untuk `erp_accounts` | Struct dibangkitkan di crates/erp_accounts/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| ACC-01-005 | selesai | 2026-12-22 | Model 3 DocType (3 child table) untuk `erp_stock` | Struct dibangkitkan di crates/erp_stock/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| ACC-01-006 | selesai | 2026-12-22 | Model 1 DocType (1 child table) untuk `erp_regional` | Struct dibangkitkan di crates/erp_regional/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| ACC-02-001 | dikerjakan | 2026-12-22 | Master (pohon): Account | Autoname, pohon, validasi induk/akar/grup/ledger/mata uang/nomor/beku, penurunan report/root type: controllers.rs, tests/ledger.rs (memory+PG). Belum: sinkron ke company anak, rename bernomor, set_merge_status, get_balance. |
| ACC-02-002 | dikerjakan | 2026-12-22 | Master: Account Category | Controller Account Category dan pembuatan otomatis dari bagan. Belum: pembaruan formula Financial Report Row saat rename. |
| ACC-02-005 | dikerjakan | 2026-12-22 | Master: Accounting Period | Autoname, overlap, tanggal; dipakai posting GL: controllers.rs, tests/ledger.rs (memory+PG). Belum: bootstrap closed_documents otomatis (before_insert). |
| ACC-02-007 | dikerjakan | 2026-12-22 | Master: Bank Account | Autoname, validasi akun company, default tunggal, hapus saldo: masters.rs, tests/ledger.rs (memory+PG). Belum: hapus contact/address, helper party bank account. |
| ACC-02-008 | selesai | 2026-12-22 | Master: Bank Account Balance | Validasi rekening company dan tanggal unik: masters.rs, tests/ledger.rs (memory+PG). Catatan: index unik DB belum dibuat (on_doctype_update). |
| ACC-02-009 | selesai | 2026-12-22 | Master: Bank Account Subtype | Tanpa logika di Python; CRUD diuji: controllers.rs, tests/ledger.rs (memory+PG). |
| ACC-02-010 | selesai | 2026-12-22 | Master: Bank Account Type | Tanpa logika di Python; CRUD diuji: controllers.rs, tests/ledger.rs (memory+PG). |
| ACC-02-016 | dikerjakan | 2026-12-22 | Master (pohon): Cost Center | Autoname, pohon, validasi: controllers.rs, tests/ledger.rs (memory+PG). Belum: konversi grup/ledger whitelisted, rename bernomor, alokasi. |
| ACC-02-017 | selesai | 2026-12-22 | Master: Coupon Code | Autoname/kode kupon dan validasi: masters.rs, tests/ledger.rs (memory+PG). |
| ACC-02-018 | dikerjakan | 2026-12-22 | Master: Dunning Type | Autoname dan validasi: masters.rs, tests/ledger.rs (memory+PG). Belum: validasi template Jinja pada isi surat. |
| ACC-02-019 | selesai | 2026-12-22 | Master: Finance Book | Tanpa logika di Python; CRUD diuji: controllers.rs, tests/ledger.rs (memory+PG). |
| ACC-02-021 | dikerjakan | 2026-12-22 | Master: Fiscal Year | Validasi tanggal/overlap dan get_fiscal_year: controllers.rs, tests/ledger.rs (memory+PG). Belum: auto_create_fiscal_year (scheduler). |
| ACC-02-022 | selesai | 2026-12-22 | Master: Item Tax Template | Autoname dan validasi akun pajak: masters.rs, tests/ledger.rs (memory+PG). |
| ACC-02-023 | selesai | 2026-12-22 | Master: Journal Entry Template | Validasi party dan company akun: masters.rs, tests/ledger.rs (memory+PG). |
| ACC-02-028 | selesai | 2026-12-22 | Master: Mode of Payment | Validasi akun/company ganda/POS: controllers.rs, tests/ledger.rs (memory+PG). |
| ACC-02-029 | selesai | 2026-12-22 | Master: Monthly Distribution | Total persentase 100%: controllers.rs, tests/ledger.rs (memory+PG). Helper distribusi per periode dipakai modul Budget, ikut saat itu. |
| ACC-02-031 | selesai | 2026-12-22 | Master: Party Link | Validasi Party Link: controllers.rs, tests/ledger.rs (memory+PG). |
| ACC-02-032 | selesai | 2026-12-22 | Master: Payment Term | Tanpa logika di Python; CRUD diuji: controllers.rs, tests/ledger.rs (memory+PG). |
| ACC-02-033 | selesai | 2026-12-22 | Master: Payment Terms Template | Porsi 100% dan term ganda: controllers.rs, tests/ledger.rs (memory+PG). |
| ACC-02-038 | selesai | 2026-12-22 | Master: Purchase Taxes and Charges Template | Autoname, default tunggal, tax category unik, validasi baris pajak/inclusive: masters.rs, tests/ledger.rs (memory+PG). |
| ACC-02-039 | selesai | 2026-12-22 | Master: Sales Taxes and Charges Template | Autoname, default tunggal, tax category unik, validasi baris pajak/inclusive: masters.rs, tests/ledger.rs (memory+PG). |
| ACC-02-040 | selesai | 2026-12-22 | Master: Share Type | Tanpa logika di Python; CRUD diuji: controllers.rs, tests/ledger.rs (memory+PG). |
| ACC-02-041 | dikerjakan | 2026-12-22 | Master: Shareholder | Larangan ubah saldo, amount, larangan hapus: masters.rs, tests/ledger.rs (memory+PG). Belum: flag from_share_transfer (bersama Share Transfer), hapus contact/address. |
| ACC-02-042 | dikerjakan | 2026-12-22 | Master: Shipping Rule | Validasi kondisi dan amount_for: masters.rs, tests/ledger.rs (memory+PG). Belum: apply ke dokumen transaksi. |
| ACC-02-044 | dikerjakan | 2026-12-22 | Master: Subscription Plan | Validasi interval: masters.rs, tests/ledger.rs (memory+PG). Belum: get_plan_rate (butuh Price List). |
| ACC-02-045 | selesai | 2026-12-22 | Master: Tax Category | Tanpa logika di Python; CRUD diuji: controllers.rs, tests/ledger.rs (memory+PG). |
| ACC-02-046 | dikerjakan | 2026-12-22 | Master: Tax Rule | Validasi (termasuk konflik rentang tanggal): masters.rs, tests/ledger.rs (memory+PG). Belum: get_tax_template/get_party_details. |
| ACC-04-004 | dikerjakan | 2026-12-22 | Port `accounts/doctype/purchase_invoice/services/gl_composer.py` | GL utang, pajak, beban, pembulatan di erp_accounts::purchase_invoice. Belum: stok, aset, valuation tax, internal transfer. |
| ACC-04-006 | dikerjakan | 2026-12-22 | Port `accounts/doctype/sales_invoice/services/gl_composer.py` | GL piutang, pajak, item, pembulatan di erp_accounts::sales_invoice. Belum: aset, internal transfer, diskon akuntansi, POS, loyalty, write off, SDBNB. |
| ACC-04-008 | dikerjakan | 2026-12-22 | Port `accounts/general_ledger.py` | general_ledger.rs: proses peta GL, gabung, balik negatif, round off, cek akun nonaktif/periode/beku/PCV, pembalikan, Payment Ledger, controller GL Entry/PLE; tests/ledger.rs (memory+PG). Belum: anggaran, alokasi cost center, entri penyeimbang/filter dimensi, immutable ledger, partial cancel, advance ledger, outstanding diuji bersama Sales/Purchase Invoice. |
| ACC-04-016 | selesai | 2026-12-22 | Port `accounts/doctype/account/chart_of_accounts/verified/standard_chart_of_accounts_with_account_number.py` | Data bagan standar bernomor di erp_accounts_core/charts. Akun yang dibuat identik dengan create_charts Python (tests/chart.rs, memory+PG). |
| ACC-04-019 | dikerjakan | 2026-12-22 | Port `accounts/doctype/account/chart_of_accounts/chart_of_accounts.py` | erp_accounts_core::chart::create_chart. Akun yang dibuat identik dengan create_charts Python (tests/chart.rs, memory+PG). Belum: bagan per negara, dari company lain, importer/unverified. |
| ACC-04-032 | selesai | 2026-12-22 | Port `accounts/doctype/account/chart_of_accounts/verified/standard_chart_of_accounts.py` | Data bagan standar di erp_accounts_core/charts. Akun yang dibuat identik dengan create_charts Python (tests/chart.rs, memory+PG). |
| ACC-05-010 | dikerjakan | 2026-12-22 | Transaksi: GL Entry | Controller GL Entry (validasi akun, party, cost center, mata uang, saldo, beku, tahun buku) di general_ledger.rs; tests/ledger.rs. Belum: validasi dimensi, outstanding Journal Entry, rename_temporarily_named_docs. |
| ACC-05-012 | dikerjakan | 2026-12-22 | Transaksi: Journal Entry | erp_accounts::journal_entry: validasi, multi mata uang, submit ke GL/Payment Ledger, cancel, amend; tests/journal_entry.rs (memory+PG). Belum: referensi invoice/order, kurs otomatis lengkap, pajak potong, aset, inter company, akun stok, batas kredit, differential test dengan Python. |
| ACC-05-017 | dikerjakan | 2026-12-22 | Transaksi: Payment Entry | erp_accounts::payment_entry: Receive/Pay mata uang company dengan alokasi invoice, GL, outstanding/status, cancel; tests/invoice_payment.rs. Belum: Internal Transfer, valuta asing, deduction/pajak, order/JE, payment term. |
| ACC-05-018 | dikerjakan | 2026-12-22 | Transaksi: Payment Ledger Entry | Controller Payment Ledger Entry dan pembuatan/delink di general_ledger.rs; tests/ledger.rs. Belum: validasi dimensi, party frozen, on_update outstanding per jenis voucher. |
| ACC-05-026 | dikerjakan | 2026-12-22 | Transaksi: Purchase Invoice | erp_accounts::purchase_invoice: pembelian tanpa stok, pajak tambah/potong, GL utang/beban/pajak/pembulatan, outstanding, cancel, bayar lewat Payment Entry; tests/invoice_payment.rs (memory+PG). Belum: update_stock, is_paid, retur, uang muka, pajak Valuation, TDS, PO/PR, differential test dengan Python. |
| ACC-05-029 | dikerjakan | 2026-12-22 | Transaksi: Sales Invoice | erp_accounts::sales_invoice: penjualan tanpa stok, taxes_and_totals, GL piutang/pajak/pendapatan/pembulatan, outstanding dan status, cancel; tests/invoice_payment.rs (memory+PG). Belum: update_stock, POS, retur, uang muka, write off, price list otomatis, payment schedule, SO/DN, differential test dengan Python. |
| AST-01-001 | selesai | 2026-12-22 | Model 26 DocType (12 child table) untuk `erp_assets` | Struct dibangkitkan di crates/erp_assets/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| BLK-01-001 | selesai | 2026-12-22 | Model 2 DocType (0 child table) untuk `erp_bulk_transaction` | Struct dibangkitkan di crates/erp_bulk_transaction/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| BUY-01-001 | selesai | 2026-12-22 | Model 2 DocType (1 child table) untuk `erp_party` | Struct dibangkitkan di crates/erp_party/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| BUY-01-002 | selesai | 2026-12-22 | Model 16 DocType (7 child table) untuk `erp_buying` | Struct dibangkitkan di crates/erp_buying/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| BUY-01-003 | selesai | 2026-12-22 | Model 1 DocType (1 child table) untuk `erp_accounts` | Struct dibangkitkan di crates/erp_accounts/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| COM-01-001 | selesai | 2026-12-22 | Model 2 DocType (1 child table) untuk `erp_communication` | Struct dibangkitkan di crates/erp_communication/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| CRM-01-001 | selesai | 2026-12-22 | Model 28 DocType (13 child table) untuk `erp_crm` | Struct dibangkitkan di crates/erp_crm/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| EDI-01-001 | selesai | 2026-12-22 | Model 2 DocType (0 child table) untuk `erp_edi` | Struct dibangkitkan di crates/erp_edi/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| FRM-01-001 | selesai | 2026-12-21 | Workspace Cargo, CI (fmt, clippy, test), konvensi error dan logging | Workspace (edition 2024, lint workspace), rust-toolchain, rustfmt, CI GitHub Actions (fmt, clippy -D warnings, test), frappe_core::Error dan frappe_core::logging. |
| FRM-01-002 | selesai | 2026-12-22 | Konfigurasi site/tenant (satu site = satu database), secrets, environment | frappe_core::conf: SiteConfig (common_site_config + site_config), DbConfig dengan override FRAPPE_DB_* seperti Python, encryption_key untuk secret; satu site per proses (erpnext-server). Teruji di tes unit dan bench CI. |
| FRM-01-003 | menunggu keputusan | 2026-12-21 | Keputusan arsitektur tertulis: strategi migrasi, codegen vs runtime, frontend (lihat README) | Database diputuskan (docs/keputusan/ADR-001-database.md): DB bersama dulu, skema baru menyusul. Frontend (API Frappe vs UI baru) belum diputuskan. |
| FRM-02-001 | selesai | 2026-12-21 | Parser JSON DocType: field, tipe, opsi, permission, flag (istable, issingle, is_tree, is_submittable) | frappe_meta::DocType/DocField/DocPerm; diuji terhadap 537 DocType ERPNext asli. |
| FRM-02-002 | selesai | 2026-12-21 | Codegen struct Rust + child table dari JSON DocType (build script) | frappe_meta::codegen + run_build_script; kode untuk 537 DocType lolos parse syn. Struct punya field `extra` (custom field) dan konstanta DOCTYPE_JSON. |
| FRM-02-003 | selesai | 2026-12-21 | Tipe field: Data, Link, Dynamic Link, Select, Currency, Float, Int, Check, Date, Datetime, Text, JSON, Table, Attach | frappe_meta::FieldType (46 tipe, dicocokkan dengan frappe/model/__init__.py) dan serde helper nilai gaya Frappe. |
| FRM-02-004 | selesai | 2026-12-22 | Custom Field dan Property Setter (perubahan DocType saat runtime) | frappe_core::custom: DocType Custom Field dan Property Setter beserta controllernya, custom::apply membuat registri tersesuaikan (dipakai frappe_http per permintaan dan scheduler per tick), sort_fields/insert_after, Store::sync_doctype mengubah tabel PostgreSQL. Belum: Custom DocPerm, DocType Link/Action/State. Tes custom_fields. |
| FRM-02-005 | selesai | 2026-12-22 | Aritmetika uang dan presisi: port flt(), cint(), aturan precision per field/mata uang (rust_decimal) | frappe_core::num: rounded (Banker's legacy/Banker's/Commercial), flt, cint, NumberSettings::precision sesuai frappe/utils/data.py. |
| FRM-03-001 | dikerjakan | 2026-12-22 | Lapisan database (sqlx) untuk MariaDB dan PostgreSQL, transaksi, pool koneksi | frappe_core::pg::PgStore (fitur `postgres`, driver sinkron sesuai ADR-002): CRUD, transaksi, tabSeries, kolom dari information_schema. 22 Des 2026: 61 tes workspace (termasuk 22 tes Python Quality dan siklus submit/cancel/amend) lulus di PostgreSQL 18.7 lokal. Single DocType di tabSingles (FRM-03-004). Belum: Store MariaDB. 22 Des 2026: PgStore::connect_site dari DbConfig (db_* site config dan FRAPPE_DB_*, search_path db_schema, REPEATABLE READ seperti Frappe), dipakai erpnext-server dengan satu koneksi per permintaan; diuji di CI (f233037). 22 Des 2026: pool PgPool/PooledStore (max_open, rollback saat kembali, idle 5 menit, cache kolom dikosongkan per pengambilan), erpnext-server --db-pool; CI 0759065 131 tes, bench ERPNext run 51081233614 lulus. |
| FRM-03-002 | dikerjakan | 2026-12-22 | Pembuatan/sinkronisasi tabel tab<DocType> dan kolom standar (name, owner, creation, modified, docstatus, idx, parent*) | frappe_core::schema: DDL MariaDB dan PostgreSQL sama dengan frappe/database/{mariadb,postgres}/schema.py (tipe kolom, kolom standar/anak, index, nama index Postgres). DDL Postgres terbukti jalan di PostgreSQL 18.7 lewat PgStore::temp_schema. 22 Des 2026: schema::alter_table (port PostgresTable.alter: kolom baru, tipe dengan USING, NOT NULL/default, index, unique tambah/lepas, index modified) + PgStore::table_columns_description/sync_table/sync_registry; tes unit dan PostgreSQL (create tidak perlu alter, sinkron idempoten), CI ef34333 135 tes. Belum: nullability, UUID, MariaDB. |
| FRM-03-003 | selesai | 2026-12-22 | Query builder generik: get_all, get_value, get_list dengan filter, urutan, paging | frappe_core::query: get_all/get_list/get_value/get_values/exists/count, Filter dengan operator Frappe (=, !=, <, >, <=, >=, like/ILIKE, not like, in, not in, between, is set/not set) dan aturan IFNULL db_query_compat, or_filters, alias, urutan bawaan; Store::query (memori dan SQL PgStore); get_list memotong halaman setelah saringan permission. Dipakai /api/resource dan Quality Procedure get_children. Tes query_api (memori dan PostgreSQL sama), CI 141 tes. Belum: timespan, descendants of, filter bertingkat, field anak/link, group_by, distinct. |
| FRM-03-004 | dikerjakan | 2026-12-22 | Single DocType (settings) dan cache nilai | Store::singles/set_singles (MemoryStore, PgStore tabSingles), frappe_core::single (get_doc, get_value dengan cast ala Frappe, set_value), pipeline dokumen membaca/menulis Single otomatis termasuk tabel anak; nilai tulisan Python dinormalkan, custom field dipertahankan. 7 tes port test_db.py/test_document.py lulus di CI (memori dan PostgreSQL 18, commit c038b3e). Belum: cache nilai per request. |
| FRM-03-005 | selesai | 2026-12-22 | Nested set untuk DocType pohon (lft/rgt, rebuild, pindah node) | frappe_core::nestedset: update_nsm (tambah/pindah node, algoritma sama dengan nestedset.py), on_update/on_trash/validate_parent/validate_ledger, ancestors_of, descendants_of, rebuild_tree; dipakai Quality Procedure, lulus di memori dan PostgreSQL. Belum: remove_subtree, hook rename/merge, get_root_of, validate_one_root, pembersihan User Permission saat hapus node. |
| FRM-03-006 | selesai | 2026-12-22 | Locking baris dan penanganan konkurensi (for update, retry deadlock) | Store::find_for_update (PgStore select ... for update) dipakai saat simpan dan hapus dokumen (load_doc_before_save/delete_doc for_update); ListQuery/StoreQuery.lock (for update, nowait, skip locked); Error::Deadlock (40P01/40001, QueryDeadlockError) dan Error::LockTimeout (55P03/57014, QueryTimeoutError); Ctx::transaction_with_retry seperti execute_job (5 ulang, jeda retry+1 detik) dipakai job scheduler Rust. Tes: retry di memori, nowait/skip locked/deadlock nyata di PostgreSQL, simpan Quality Goal serentak dua koneksi. CI b212c01 145 tes. Belum: kunci file dokumen (doc.lock untuk queue_action), for update Single. |
| FRM-04-001 | selesai | 2026-12-22 | Trait DocController dengan hook validate, before_save, on_update, on_submit, on_cancel, on_trash, dll. | frappe_core::document::Controller: 17 hook default kosong, urutan sama dengan frappe/model/document.py (diuji). |
| FRM-04-002 | selesai | 2026-12-22 | Pipeline insert/save/submit/cancel/amend/delete dalam satu transaksi DB | insert/save/submit/cancel/amend/delete dalam satu transaksi, cek timestamp, sinkron tabel anak; permission (FRM-05) dicek; diuji di memori dan PostgreSQL. Belum: cek back-link saat delete, Version log. 22 Des 2026 (malam): cek back-link statis dan Dynamic Link sesudah on_cancel dan sebelum hapus (frappe_core::links, LinkExistsError, ignore_links_on_delete, ignore_linked_doctypes, force_delete), on_change saat hapus, DocShare/Version ikut terhapus, Version log. Tes document_rules di memori dan PostgreSQL. Sisa kecil: delete Single, revert_series_if_last saat hapus. |
| FRM-04-003 | selesai | 2026-12-22 | Validasi generik: mandatory, Link ada, Select valid, fetch_from, allow_on_submit, unique | frappe_core::validate: mandatory, Link/Dynamic Link + dokumen batal, Select, fetch_from, non_negative, panjang, allow_on_submit. Belum: unique (dibebankan ke index DB), set_only_once, opsi Data (Email/Phone/URL). 22 Des 2026 (malam): set_only_once, unique (UniqueValidationError), min/max, opsi Data Email/Name/Phone/URL/IBAN dan skema URL Attach. Sisa kecil: field Phone per kode negara, sanitasi HTML. |
| FRM-04-004 | selesai | 2026-12-22 | Naming: naming series (tabSeries), autoname field/hash/format, amend NAMA-1 | frappe_core::naming: field:, naming_series:, format:, ekspresi #, Prompt, hash, amend NAMA-1, Single, variabel series dari registri (FY/ABBR dst. didaftarkan modul). Belum: autoincrement, UUID, Document Naming Rule. |
| FRM-04-005 | selesai | 2026-12-22 | Event bus doc_events (hook lintas modul) dan registri hook per app | Registry::doc_event(doctype atau *, DocEvent, handler) dijalankan sesudah method controller dengan urutan Frappe (DocType lalu *); Registry::ignore_links_on_delete. Registri hook lain (scheduler_events, has_permission, permission_query_conditions, naming_series_variables, whitelist) sudah ada. Tes doc_events_run_after_controller_hooks. |
| FRM-05-001 | selesai | 2026-12-22 | User, Role, sesi login, token API, password hashing | frappe_core::users: DocType inti (User, User Type, Role, Has Role, User Permission, DocShare; subset field Frappe), add_user (user_type dari desk_access role), add_role; permissions::roles (role otomatis All/Guest/Desk User). frappe_core::auth: token API (header token/Basic, api_secret Fernet di __Auth dengan encryption_key site config, sama dengan Python), restrict_ip dengan pengecualian 2FA, client_ip dari X-Forwarded-For lewat proxy tepercaya. Belum: controller User lengkap, login password dan sesi (sid), hashing password, OAuth, auth_hooks, log kegagalan ke Activity Log. 22 Des 2026 (malam): password pbkdf2_sha256/argon2 kompatibel passlib (frappe_core::password), login/sesi/logout di tabSessions dengan sid ter-hash (frappe_core::session: cek kredensial, penguncian percobaan gagal, jam login, restrict_ip, deny_multiple_sessions, kedaluwarsa), cookie sid + CSRF di frappe_http, /api/method/login dan logout bila tanpa upstream (dengan upstream Python yang login, Rust mengenali sesinya). Belum: 2FA (login password ditolak bila aktif), OAuth, auth_hooks, reset password, Activity Log, controller User lengkap. |
| FRM-05-002 | selesai | 2026-12-22 | Role permission per DocType (read/write/create/submit/cancel/amend/report/export/print/share) | frappe_core::permissions: Perm, role_permissions (termasuk if_owner), has_permission level DocType dan dokumen, child table lewat induk, check/check_doc; dicek di pipeline (create, write, submit/cancel atas dokumen dan versi DB, delete). Belum: Custom DocPerm, permission type kustom, cache per request. |
| FRM-05-003 | selesai | 2026-12-22 | User Permission (pembatasan record) dan filter permission_query_conditions/has_permission | user_permissions (turunan pohon kecuali hide_descendants), has_user_permission (dokumen, Link, baris anak, strict), get_list dengan syarat add_permission_conditions (if_owner, User Permission, share), hook has_permission dan permission_query di Registry. Syarat list dievaluasi per baris, belum ke SQL (FRM-03-003). |
| FRM-05-004 | dikerjakan | 2026-12-22 | Permission level per field (permlevel) dan share dokumen | Reset field permlevel > 0 saat insert/save (validate_higher_perm_levels), permlevel_access, share (users::add_share, hak read/write/submit/share, everyone, disable_document_sharing). Saring field permlevel saat baca (apply_fieldlevel_read_permissions, juga baris anak dan field list API). Belum: mask, hapus share, notifikasi. |
| FRM-06-001 | dikerjakan | 2026-12-22 | Server HTTP (axum): /api/resource/<DocType> CRUD generik | Crate frappe_http (axum 0.8): /api/resource dan /api/v1/resource list/create/read/update/delete seperti frappe/api/v1.py, error format v1 (exc_type, _server_messages), per permintaan spawn_blocking + validate_auth + satu transaksi. frappe_core::resource: CRUD generik untuk DocType yang controllernya didaftarkan (Registry::controller; erp_quality mendaftarkan 8), list dengan fields, filter =, order_by, limit, as_dict. Tes HTTP dengan Quality Goal. CI GitHub (09087bc): fmt, clippy --all-features, 106 tes lulus di memori dan PostgreSQL 18. Binary erpnext-server (crate erpnext_server): site config, PostgreSQL per permintaan, setting System Settings per permintaan, App::with_upstream meneruskan DocType/fungsi yang belum diport ke gunicorn Python, shutdown rapi; CI f233037 130 tes. Diuji di bench ERPNext sekali pakai (bench.yml: pilot, Frappe develop, ERPNext d3b730007, PostgreSQL): 34 pemeriksaan Rust vs Python lulus (run 51071436520, 6b8109c); dokumen tanpa null seperti as_dict(no_nulls). Beda diketahui: teks "" tidak dikirim Rust. Belum: pool koneksi (FRM-03-001), multi-site per Host, TLS, sesi sid, child table langsung, run_method, expand_links, operator filter selain =, proxy ke Python untuk DocType yang belum diport. |
| FRM-06-002 | dikerjakan | 2026-12-22 | /api/method/<path>: registri fungsi whitelist dengan tipe argumen | frappe_core::method: Registry::whitelist(path, Method::new(f)) dengan allow_guest, xss_safe, allow_website_user, methods (GET menambah QUERY); execute seperti execute_cmd/is_whitelisted (Method not found, AppDisabledError, Guest, enforce_website_user_check, Not permitted, sanitasi argumen Guest, buang flags/ignore_permissions/cmd). Argumen bertipe struct Deserialize dengan konversi longgar ala pydantic (FrappeTypeError dengan pesan Python). frappe_http: /api/method dan /api/v1/method, make_form_dict, {"message": ...}, transaksi GET dibatalkan dan POST/PUT/DELETE disimpan (Ctx::commit = frappe.flags.commit). Dipakai erp_quality: get_children dan add_node Quality Procedure. CI GitHub (5e3fdd2): 115 tes lulus di memori dan PostgreSQL. Belum: override_whitelisted_methods, Server Script API, run_doc_method, rate limit, multipart. |
| FRM-06-003 | selesai | 2026-12-22 | Query pencarian Link field (search_link) dan registri query kustom | frappe_core::search: search_link/search_widget (field pencarian, filter, enabled/disabled, relevansi, label judul, ignore_user_permissions tervalidasi), Registry::search_query dan standard_query; /api/method/frappe.desk.search.search_link. Belum: DocType terjemahan, include_image, permission select. |
| FRM-07-001 | selesai | 2026-12-22 | Antrian job latar belakang persisten (enqueue, retry, timeout, antrian short/long) | frappe_core::queue: antrian persisten di DocType tambahan Rust Job (queue short/default/long, args, dedup job_id, retry berjeda, timeout/recover, for update skip locked, baris ikut transaksi pemanggil), Registry::job, loop pekerja queue::work. Tabel hanya dibuat lewat queue::ensure_table (opt-in). Belum dipasang di erpnext-server karena belum ada modul yang mengantrikan job. Job Python tetap di RQ (ADR-003). |
| FRM-07-002 | selesai | 2026-12-22 | Scheduler cron (all, hourly, daily, weekly, monthly, versi _long, cron kustom) | frappe_core::scheduler: Registry::scheduler_event, sync_jobs (tanpa hapus baris Python), next_execution sama dengan Frappe (CRON_MAP, offset Maintenance sha1(site)%60, fallback creation), parser cron ala croniter, run_pending + Scheduled Job Log (Start/Complete/Failed, rollback job gagal), sleep_duration, Forwarder/BenchForwarder untuk job Python (ADR-003 opsi 1). tick: is_scheduler_inactive (maintenance_mode, pause_scheduler, disable_scheduler, System Settings.enable_scheduler), is_dormant dan schedule_jobs_based_on_activity (Frappe Cloud), job app di disabled_apps dilewati; SchedulerSettings::load dari site config. CI GitHub (f8cabc6): fmt, clippy --all-features, 93 tes lulus di memori dan PostgreSQL 18. Proses loop: scheduler::run_loop (sync_jobs, scheduler_tick_interval, setting site per tick) lewat erpnext-server --scheduler. BenchForwarder + SchedulerSettings diuji di bench CI (bench.yml): job Python diteruskan, dijalankan worker, log Complete. Seluruh frekuensi dan cron kustom sudah ada dan teruji. |
| FRM-08-001 | selesai | 2026-12-22 | Kerangka laporan: Script Report, Query Report, Report Builder; filter dan ekspor | frappe_core::report: registri Script Report (kolom, data, filter), role dan permission report, saringan User Permission kolom Link, baris total, ekspor CSV (permission export, aman dari rumus spreadsheet), /api/method/frappe.desk.query_report.run. Belum: Query Report SQL, Report Builder, Custom/Prepared Report, Excel. |
| FRM-09-001 | selesai | 2026-12-22 | Version (riwayat perubahan field), Comment, Activity log | Version log (frappe_core::version), Comment (frappe_core::collab::add_comment, cache _comments, sanitasi HTML ketat; rename menambah komentar Edit), DocType Activity Log terdaftar. Belum: entri Activity Log otomatis (menunggu login), mention/notifikasi, get_formatted pada Version. |
| FRM-09-002 | dikerjakan | 2026-12-22 | Assignment (ToDo), Tag, Auto Repeat (dokumen berulang) | Penugasan ToDo (assign/close/cancel seperti assign_to.py, _assign, komentar Assigned, share otomatis) dan Tag (add_tag/remove_tag, _user_tags, Tag Link) di frappe_core::collab. Belum: Auto Repeat (butuh pemetaan dokumen dan job), Assignment Rule, notifikasi. |
| FRM-09-003 | selesai | 2026-12-22 | File attachment dan penyimpanan file | frappe_core::files: DocType File, unggah ke public/private files (nama aman, dedup content_hash, ukuran dan jumlah lampiran maksimum, konten aktif publik dibatasi), baca dengan cek hak, hapus setelah commit, lampiran ikut terhapus dengan dokumen. Ctx::after_commit/after_rollback. Belum: folder, thumbnail, EXIF, File Blob/penyimpanan objek, endpoint upload_file (multipart). |
| FRM-09-005 | selesai | 2026-12-22 | Rename dokumen dan pembaruan semua Link yang merujuk | frappe_core::rename::rename (rename dan merge): cek seperti validate_rename, hook before_rename/after_rename, pembaruan Link (Single dan baris anak), Dynamic Link, field autoname, parent baris anak, Version; Store::rename (SQL update di PostgreSQL). Belum: rename DocType, File, ToDo, user settings, __Auth. Tes rename. |
| FRM-09-006 | dikerjakan | 2026-12-22 | Terjemahan dan format angka/tanggal/mata uang per pengguna | frappe_core::format: fmt_money (semua format angka, currency, hide_currency_symbol), money_in_words dan in_words (Inggris, lakh/crore), golden test dari kode Python asli. Ctx::number_format dari System Settings. Belum: Translation/_() dan format tanggal per pengguna. |
| FRM-10-001 | selesai | 2026-12-22 | DocType bawaan: Currency, Country, Language, Gender, Salutation | frappe_core::doctypes (codegen dari JSON frappe/frappe) + builtin::register: Currency, Country (kode ISO alpha-2), Language (regex, default pengguna), Gender, Salutation. Belum: impor data negara/mata uang/bahasa bawaan. Tes builtin. |
| FRM-10-002 | selesai | 2026-12-22 | DocType bawaan: Address, Contact, Dynamic Link (relasi ke Customer/Supplier/Lead) | Address (autoname, link dari kontak pemilik, alamat utama/pengiriman tunggal), Contact (nama lengkap, email/telepon utama, tautan User, kontak utama tunggal), Dynamic Link (link_title, dedup). Belum: template alamat Jinja, API get_default_address/address_query. |
| FRM-10-003 | selesai | 2026-12-22 | DocType bawaan: UTM Campaign/Source/Medium, Module Def, Error Log, Event | UTM Campaign/Source/Medium, Module Def, Error Log, Event (validate). Belum: komunikasi/pengulangan/sinkron Google Event, validate_placement Module Def. |
| FRM-11-001 | dikerjakan | 2026-12-22 | Harness differential test: jalankan skenario yang sama di ERPNext Python dan Rust, bandingkan GL/SLE/total | tools/golden/frappe_stub.py menjalankan fungsi Python Frappe/ERPNext asli (lewat AST, frappe tiruan) untuk membuat golden test; dipakai money.py. Belum: perbandingan GL/SLE ujung ke ujung dengan ERPNext berjalan. |
| INT-01-001 | selesai | 2026-12-22 | Model 1 DocType (0 child table) untuk `erp_integrations` | Struct dibangkitkan di crates/erp_integrations/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| MFG-01-001 | selesai | 2026-12-22 | Model 53 DocType (34 child table) untuk `erp_manufacturing` | Struct dibangkitkan di crates/erp_manufacturing/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| MNT-01-001 | selesai | 2026-12-22 | Model 5 DocType (3 child table) untuk `erp_maintenance` | Struct dibangkitkan di crates/erp_maintenance/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| PRJ-01-001 | selesai | 2026-12-22 | Model 15 DocType (5 child table) untuk `erp_projects` | Struct dibangkitkan di crates/erp_projects/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| PRT-01-001 | selesai | 2026-12-22 | Model 2 DocType (2 child table) untuk `erp_portal` | Struct dibangkitkan di crates/erp_portal/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| QMS-01-001 | selesai | 2026-12-21 | Model 16 DocType (8 child table) untuk `erp_quality` | erp_quality: 16 struct dibangkitkan build.rs dari doctypes/*.json; tes baca/tulis dokumen API. |
| QMS-02-001 | selesai | 2026-12-22 | Master: Non Conformance | Naming, default, validasi, fetch_from process_owner jalan; semua tes Python diport dan lulus, termasuk Quality Manager membuat Non Conformance. |
| QMS-02-002 | selesai | 2026-12-22 | Master: Quality Action | Hook validate (status dari resolusi) diport; tes Python lulus. Permission dari JSON DocType berlaku lewat frappe_core::permissions. |
| QMS-02-003 | selesai | 2026-12-22 | Master: Quality Feedback | set_parameters + validate diport; 5 tes Python lulus, termasuk Quality Manager memilih template (search_link diganti permissions::get_list). |
| QMS-02-004 | selesai | 2026-12-22 | Master: Quality Feedback Template | validate (parameter kosong/duplikat) diport; tes Python lulus. Permission dari JSON DocType berlaku lewat frappe_core::permissions. |
| QMS-02-005 | selesai | 2026-12-22 | Master: Quality Goal | Tanpa hook controller; naming/default/validasi generik dan tes Python lulus. Permission dari JSON DocType berlaku lewat frappe_core::permissions. |
| QMS-02-006 | selesai | 2026-12-22 | Master: Quality Meeting | Naming format:QA-MEET-{YY}-{MM}-{DD}-{###} dan tes Python lulus. Permission dari JSON DocType berlaku lewat frappe_core::permissions. |
| QMS-02-007 | dikerjakan | 2026-12-22 | Master (pohon): Quality Procedure | Controller (before_save, on_update, on_trash) dan get_children (dengan cek read) diport; endpoint get_children dan add_node lewat /api/method (FRM-06-002, erp_quality::api), test_add_node diport. Lulus di memori dan PostgreSQL. |
| QMS-02-008 | selesai | 2026-12-22 | Master: Quality Review | validate (salin objective dari goal, cek objective, status) diport; 5 tes Python lulus. Permission dari JSON DocType berlaku lewat frappe_core::permissions. |
| QMS-08-001 | selesai | 2026-12-22 | Job daily_maintenance: `erpnext.quality_management.doctype.quality_review.quality_review.review` | erp_quality::register mendaftarkan jobs::review sebagai daily_maintenance dengan method Python yang sama; diuji lewat scheduler (offset site, sekali sehari, log Complete) dan tes Python. Menurut ADR-003 job ini dijalankan Rust setelah proses bench schedule Python dimatikan. |
| REG-01-001 | selesai | 2026-12-22 | Model 5 DocType (1 child table) untuk `erp_regional` | Struct dibangkitkan di crates/erp_regional/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| SEL-01-001 | selesai | 2026-12-22 | Model 4 DocType (3 child table) untuk `erp_party` | Struct dibangkitkan di crates/erp_party/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| SEL-01-002 | selesai | 2026-12-22 | Model 16 DocType (5 child table) untuk `erp_selling` | Struct dibangkitkan di crates/erp_selling/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| SET-01-001 | selesai | 2026-12-22 | Model 39 DocType (11 child table) untuk `erp_setup` | erp_setup: struct 40 DocType dibangkitkan dari JSON ERPNext; tabel PostgreSQL dibuat dari metadata dan round-trip semua DocType non-Single lulus. |
| SET-01-002 | selesai | 2026-12-22 | Model 1 DocType (1 child table) untuk `erp_selling` | Struct dibangkitkan di crates/erp_selling/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| SET-02-001 | dikerjakan | 2026-12-22 | Master: Authorization Rule | erp_setup::controllers: validate_rule, duplikat, master_name diuji. Belum: tes Python lengkap. |
| SET-02-002 | selesai | 2026-12-22 | Master: Branch | erp_setup: tanpa logika controller di Python; naming/default/permission generik dari JSON, round-trip teruji. |
| SET-02-003 | dikerjakan | 2026-12-22 | Master: Brand | erp_setup::controllers: validate_item_defaults. Belum: get_brand_defaults, tes Python. |
| SET-02-005 | dikerjakan | 2026-12-22 | Master: Currency Exchange | erp_setup::controllers: autoname dan validasi diuji. Belum: get_exchange_rate dan tes Python-nya. |
| SET-02-006 | dikerjakan | 2026-12-22 | Master (pohon): Customer Group | erp_setup::controllers: pohon satu akar, akun pihak, credit limit, cek nama Customer. Belum: tes Python lengkap (butuh Customer dan Account). |
| SET-02-007 | dikerjakan | 2026-12-22 | Master (pohon): Department | erp_setup::controllers: autoname singkatan Company, induk grup/satu company, rename diuji. Belum: get_children/add_node, delete_events. |
| SET-02-008 | selesai | 2026-12-22 | Master: Designation | erp_setup: tanpa logika controller di Python; naming/default/permission generik dari JSON, round-trip teruji. |
| SET-02-009 | dikerjakan | 2026-12-22 | Master: Driver | erp_setup::controllers: tanggal SIM dan user karyawan. Belum: alamat default transporter, tes Python. |
| SET-02-012 | selesai | 2026-12-22 | Master: Employee Group | Validasi karyawan ganda diport dan diuji. |
| SET-02-013 | dikerjakan | 2026-12-22 | Master: Holiday List | erp_setup::controllers: validasi, total, urutan, hari libur mingguan, is_holiday diuji. Belum: hari libur nasional (pustaka holidays), API. |
| SET-02-014 | selesai | 2026-12-22 | Master: Incoterm | erp_setup: tanpa logika controller di Python; naming/default/permission generik dari JSON, round-trip teruji. |
| SET-02-015 | dikerjakan | 2026-12-22 | Master (pohon): Item Group | erp_setup::controllers: pohon, default, pajak ganda diuji. Belum: get_company_resolved_defaults, tes Python lengkap. |
| SET-02-016 | dikerjakan | 2026-12-22 | Master: Party Type | erp_setup::controllers: cek GL Entry. Belum: get_party_type, tes. |
| SET-02-017 | selesai | 2026-12-22 | Master: Quotation Lost Reason | erp_setup: tanpa logika controller di Python; naming/default/permission generik dari JSON, round-trip teruji. |
| SET-02-018 | dikerjakan | 2026-12-22 | Master: Sales Partner | erp_setup::controllers: route unik, target, website https diuji. Belum: halaman web. |
| SET-02-019 | dikerjakan | 2026-12-22 | Master (pohon): Sales Person | erp_setup::controllers: pohon, target, employee unik, penghalang nonaktif. Belum: dashboard, tes dengan transaksi. |
| SET-02-020 | dikerjakan | 2026-12-22 | Master (pohon): Supplier Group | erp_setup::controllers: pohon, akun per company diuji. Belum: cek dengan Account sungguhan. |
| SET-02-021 | dikerjakan | 2026-12-22 | Master: Terms and Conditions | erp_setup::controllers: modul berlaku dan validate_terms diuji. Belum: template Jinja. |
| SET-02-022 | dikerjakan | 2026-12-22 | Master (pohon): Territory | erp_setup::controllers: pohon, target diuji. Belum: tes Python lengkap. |
| SET-02-023 | dikerjakan | 2026-12-22 | Master: UOM | erp_setup::controllers: enabled dan merge. Belum: tes Python. |
| SET-02-024 | selesai | 2026-12-22 | Master: UOM Conversion Factor | Validasi nilai, UOM beda, dan duplikat dua arah diport dan diuji. |
| SET-02-025 | selesai | 2026-12-22 | Master: Vehicle | Validasi tanggal asuransi dan cek karbon diport dan diuji. |
| STK-01-001 | selesai | 2026-12-22 | Model 40 DocType (12 child table) untuk `erp_stock_core` | 40 DocType dibangkitkan di erp_stock_core; round-trip tests/models.rs (memory+PG). |
| STK-01-002 | selesai | 2026-12-22 | Model 1 DocType (1 child table) untuk `erp_setup` | Struct dibangkitkan di crates/erp_setup/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| STK-01-003 | selesai | 2026-12-22 | Model 1 DocType (1 child table) untuk `erp_party` | Struct dibangkitkan di crates/erp_party/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| STK-01-004 | selesai | 2026-12-22 | Model 36 DocType (19 child table) untuk `erp_stock` | Struct dibangkitkan di crates/erp_stock/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| STK-02-002 | dikerjakan | 2026-12-22 | Master: Bin | Bin: get_or_make_bin, projected_qty, saldo dari ledger. Belum: reserved qty dari order/produksi/subkontrak. |
| STK-02-003 | selesai | 2026-12-22 | Master: Customs Tariff Number | Tanpa logika di Python; CRUD diuji: masters.rs, tests/masters.rs (memory+PG). |
| STK-02-006 | selesai | 2026-12-22 | Master: Item Alternative | Validasi Item Alternative: masters.rs, tests/masters.rs (memory+PG). |
| STK-02-007 | dikerjakan | 2026-12-22 | Master: Item Attribute | Validasi numeric/duplikat, propagasi disabled: masters.rs, tests/masters.rs (memory+PG). Belum: dampak ke item varian. |
| STK-02-008 | selesai | 2026-12-22 | Master: Item Lead Time | Kapasitas per hari dan supplier: masters.rs, tests/masters.rs (memory+PG). |
| STK-02-009 | selesai | 2026-12-22 | Master: Item Manufacturer | Duplikat dan default manufacturer di Item: masters.rs, tests/masters.rs (memory+PG). |
| STK-02-010 | selesai | 2026-12-22 | Master: Item Price | Validasi, detail price list/item, duplikat: masters.rs, tests/masters.rs (memory+PG). |
| STK-02-011 | dikerjakan | 2026-12-22 | Master: Manufacturer | CRUD diuji: masters.rs, tests/masters.rs (memory+PG). Belum: onload address/contact. |
| STK-02-012 | selesai | 2026-12-22 | Master: Price List | Validasi, default di Settings (bila ada), sinkron Item Price: masters.rs, tests/masters.rs (memory+PG). |
| STK-02-014 | selesai | 2026-12-22 | Master: Quality Inspection Parameter | Tanpa logika di Python; CRUD diuji: masters.rs, tests/masters.rs (memory+PG). |
| STK-02-015 | selesai | 2026-12-22 | Master: Quality Inspection Parameter Group | Tanpa logika di Python; CRUD diuji: masters.rs, tests/masters.rs (memory+PG). |
| STK-02-016 | selesai | 2026-12-22 | Master: Quality Inspection Template | Parameter ganda dan kriteria: masters.rs, tests/masters.rs (memory+PG). |
| STK-02-018 | selesai | 2026-12-22 | Master: Shipment Parcel Template | Dimensi harus > 0: masters.rs, tests/masters.rs (memory+PG). |
| STK-02-020 | dikerjakan | 2026-12-22 | Master: Stock Entry Type | Validasi Stock Entry Type: masters.rs, tests/masters.rs (memory+PG). Belum: ManufactureEntry (bersama Stock Entry). |
| STK-02-021 | selesai | 2026-12-22 | Master: UOM Category | Tanpa logika di Python; CRUD diuji: masters.rs, tests/masters.rs (memory+PG). |
| STK-02-022 | dikerjakan | 2026-12-22 | Master (pohon): Warehouse | Warehouse: autoname, pohon, larangan hapus bila ada stok/ledger/anak. Belum: konversi grup/ledger, akun inventory, onload address. |
| STK-02-023 | selesai | 2026-12-22 | Master: Warehouse Type | Larangan hapus Transit: masters.rs, tests/masters.rs (memory+PG). |
| STK-04-001 | dikerjakan | 2026-12-22 | Port `stock/stock_ledger.py` | balance.rs (process_sle tanpa serial/batch, identik Python pada 327.183 pergerakan acak) dan ledger.rs (make_sl_entries, batal, entri mundur, stok negatif, Bin); tests/balance.rs, tests/ledger.rs (memory+PG). Belum: serial/batch, Standard Cost, dimensi, stok cadangan, repost antar gudang, GL perpetual. |
| STK-04-042 | selesai | 2026-12-22 | Port `stock/valuation.py` | erp_stock_core/src/valuation.rs (FIFO/LIFO, f64); 281.079 operasi acak identik bit-per-bit dengan Python, 400 kasus di-commit. |
| STK-05-014 | dikerjakan | 2026-12-22 | Transaksi: Stock Entry | erp_stock::stock_entry: Material Receipt/Issue/Transfer, posting Stock Ledger + Bin + GL perpetual inventory, cancel; tests/stock_entry.rs (memory+PG). Belum: manufaktur/repack/subkontrak, serial/batch, biaya tambahan, material request/pick list, differential test dengan Python. |
| STK-05-015 | dikerjakan | 2026-12-22 | Transaksi: Stock Ledger Entry | Controller SLE: wajib, gudang, tahun buku, pembekuan; tests/ledger.rs. Belum: batch kedaluwarsa, dimensi, role transaksi mundur, serial/batch bundle. |
| STK-05-016 | dikerjakan | 2026-12-22 | Transaksi: Stock Reconciliation | erp_stock::stock_reconciliation: stok awal dan penyesuaian non serial/batch, GL, cancel; tests/reconciliation.rs (memory+PG). Belum: serial/batch, Adjustment Entry, Standard Cost, differential test dengan Python. |
| SUB-01-001 | selesai | 2026-12-22 | Model 13 DocType (9 child table) untuk `erp_subcontracting` | Struct dibangkitkan di crates/erp_subcontracting/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| SUP-01-001 | selesai | 2026-12-22 | Model 11 DocType (5 child table) untuk `erp_support` | Struct dibangkitkan di crates/erp_support/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| TEL-01-001 | selesai | 2026-12-22 | Model 5 DocType (1 child table) untuk `erp_telephony` | Struct dibangkitkan di crates/erp_telephony/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| TRX-04-007 | dikerjakan | 2026-12-22 | Port `taxes_and_totals.py`: Hitung baris, diskon, pajak berantai, pembulatan, grand total (juga dipakai frontend) | erp_transactions::taxes_and_totals: port calculate_taxes_and_totals (baris, margin/diskon, pajak berantai dan inklusif, diskon tambahan, pembulatan, grand total, rincian pajak per item, uang muka, POS, outstanding) dengan f64 dan pembulatan persis Python (ADR-004). Differential test terhadap kelas Python asli: 90.000 dokumen acak sama di semua field (800 disimpan di repo). Belum: integrasi ke dokumen Sales/Purchase (menunggu DocType), Shipping Rule, Pricing Rule, validasi Item Tax Template, diskon hasil mapping, landed taxes, breakup HTML. |
| TRX-04-010 | dikerjakan | 2026-12-22 | Port `status_updater.py`: StatusUpdater berbasis konfigurasi: per_billed, per_delivered, per_received | erp_transactions::status_updater: status_map 14 DocType (cocok 2100 kasus terhadap kondisi Python asli), get_status/set_status, update_qty (dua sumber, cancel), persen induk (baris closed), status turunan, cek kelebihan dengan allowance. Belum: validate_qty (tanda qty/rate negatif, role bypass, get_allowance_for dari Item/Settings), validate_closed_source_items, billing dokumen bernilai nol. |
| TRX-11-001 | dikerjakan | 2026-12-22 | Golden test taxes_and_totals dan pricing: skenario diskon, pajak inklusif, multi-mata uang, pembulatan | Golden test taxes_and_totals (diskon, pajak inklusif, multi mata uang, pembulatan) ada; pricing menunggu TRX-04-023. |
| UTL-01-001 | selesai | 2026-12-22 | Model 1 DocType (1 child table) untuk `erp_party` | Struct dibangkitkan di crates/erp_party/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| UTL-01-002 | selesai | 2026-12-22 | Model 3 DocType (0 child table) untuk `erp_utilities` | Struct dibangkitkan di crates/erp_utilities/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |

## Daftar file

| No | Modul | Kode | Tugas | Poin | XL | Transaksi | Laporan |
|---|---|---|---|---|---|---|---|
| 00 | [Frappe Framework](00-frappe-core.md) | FRM | 46 | 217 | 1 | - | - |
| 01 | [Mesin transaksi bersama](01-transaksi-bersama.md) | TRX | 40 | 275 | 9 | - | - |
| M01 | [Setup](M01-setup.md) | SET | 86 | 191 | 2 | 1 | 0 |
| M02 | [Accounts](M02-accounts.md) | ACC | 380 | 1250 | 17 | 31 | 57 |
| M03 | [Stock](M03-stock.md) | STK | 294 | 1012 | 16 | 17 | 54 |
| M04 | [Selling](M04-selling.md) | SEL | 90 | 243 | 2 | 5 | 23 |
| M05 | [Buying](M05-buying.md) | BUY | 64 | 155 | 1 | 4 | 10 |
| M06 | [Manufacturing](M06-manufacturing.md) | MFG | 151 | 535 | 8 | 8 | 21 |
| M07 | [Projects](M07-projects.md) | PRJ | 52 | 124 | 1 | 2 | 5 |
| M08 | [CRM](M08-crm.md) | CRM | 78 | 137 | 0 | 2 | 9 |
| M09 | [Assets](M09-assets.md) | AST | 54 | 145 | 1 | 8 | 3 |
| M10 | [Subcontracting](M10-subcontracting.md) | SUB | 27 | 105 | 3 | 3 | 3 |
| M11 | [Support](M11-support.md) | SUP | 31 | 57 | 0 | 0 | 4 |
| M12 | [Maintenance](M12-maintenance.md) | MNT | 9 | 22 | 0 | 2 | 1 |
| M13 | [Quality Management](M13-quality-management.md) | QMS | 22 | 26 | 0 | 0 | 1 |
| M14 | [Regional](M14-regional.md) | REG | 30 | 57 | 0 | 0 | 4 |
| M15 | [ERPNext Integrations](M15-erpnext-integrations.md) | INT | 8 | 16 | 0 | 0 | 0 |
| M16 | [Telephony](M16-telephony.md) | TEL | 13 | 17 | 0 | 1 | 0 |
| M17 | [Communication](M17-communication.md) | COM | 3 | 5 | 0 | 0 | 0 |
| M18 | [Bulk Transaction](M18-bulk-transaction.md) | BLK | 6 | 10 | 0 | 0 | 0 |
| M19 | [EDI](M19-edi.md) | EDI | 8 | 18 | 0 | 0 | 0 |
| M20 | [Portal](M20-portal.md) | PRT | 4 | 6 | 0 | 0 | 0 |
| M21 | [Utilities](M21-utilities.md) | UTL | 21 | 31 | 0 | 0 | 1 |

## Memakai CSV

[`tasks.csv`](tasks.csv) berisi semua tugas dengan kolom yang sama (UTF-8, bisa dibuka di Excel atau Google Sheets, atau diimpor ke GitHub Projects/Jira). Data yang sama ada di `data/tasks.json`.

## Membangkitkan ulang

Dari folder `erpnext-rust`:

```powershell
python -I tools\analyze_erpnext.py ..\erpnext data\erpnext_survey.json
python -I tools\gen_docs.py data\erpnext_survey.json .
python -I tools\collect_tasks.py ..\erpnext data\erpnext_survey.json data\task_sources.json
python -I tools\gen_plan.py
```
