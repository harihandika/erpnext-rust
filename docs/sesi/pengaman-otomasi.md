# Sesi pengaman-otomasi (1 Jan 2027): rancangan pengaman otomasi situs Frappe

Branch: `pengaman-otomasi`, dari `main` `8ce9d6d`. **Belum ada kode.** Sesi ini hanya menelaah dua PR yang menunggu,
dan merancang tes untuk tiket baru di bawah. Dua dari empat agen bantu dibatalkan sebelum selesai (lihat "Belum
selesai").

## Arah proyek (disampaikan pemilik 31 Des)

Proyek ini sistem milik pemilik sendiri: dipasang di perusahaan tempat pemilik bekerja berikutnya, berdampingan dengan
ERPNext yang sudah ada, tersambung dengan sistem lain, dan harus bisa dirawat bertahun-tahun. Penjualan sebagai produk
bukan tujuan utama. Akibatnya ukuran keberhasilan adalah **aman dipasang dan bisa dipercaya**, bukan kecepatan saja.

- Migrasi dibatasi sampai Accounts, Stock, Selling, Buying, Setup, mesin transaksi, lalu **Manufacturing**. CRM,
  Projects, Assets, Support, Maintenance, dan modul kecil tetap dilayani ERPNext Python (cakupan dan hitungan poin:
  [APLIKASI.md](../APLIKASI.md) bagian 6).
- GRAND-PLAN belum diubah dan masih menyebut tujuan "dijual sebagai produk", multi-tenant, dan fase 5. Pemilik belum
  menyetujui perubahan teks itu. Jangan mengubahnya tanpa izin.
- Kesimpulan lisan dari sesi sebelumnya (belum jadi keputusan tertulis): gerbang fase 0 sebaiknya ditambah ukuran
  "aman dipasang" (bagian di bawah), dan versi target ERPNext harus ditentukan (`version-16` atau `develop`).

## Masalah yang dituju tiket ini

Rust melayani CRUD `/api/resource/<DocType>` untuk DocType yang punya controller Rust (Accounts, Stock, Sales Order,
Purchase Order, Quality). Rust **belum menjalankan otomasi situs Frappe**: Webhook, Workflow, Server Script, Notification,
Assignment Rule, Document Naming Rule, Auto Repeat. Dokumen yang ditulis lewat Rust melewatinya tanpa pesan. Contoh:
dokumen yang wajib disetujui lewat Workflow bisa disubmit lewat API tanpa persetujuan (dugaan dari pembacaan kode,
belum diuji). Klien REST biasanya tidak mengamati ini, jadi kegagalannya diam.

Simpan dan submit dari layar desk memang masih lewat Python; yang terkena adalah REST API, yaitu jalur yang dipakai
integrasi dengan sistem lain.

## Kontrak usulan (belum disetujui pemilik)

Untuk DocType yang dilayani Rust: bila situs punya otomasi **aktif** yang belum diimplementasikan Rust dan berlaku
untuk DocType itu, Rust tidak melayani operasi yang terpengaruh. Dengan `--upstream`, permintaan diteruskan ke Python.
Tanpa upstream, permintaan ditolak dengan pesan jelas dan database tidak berubah.

- Operasi tulis yang terpengaruh: POST, PUT (termasuk submit dan cancel lewat `docstatus`), DELETE, `run_doc_method`.
  Otomasi: Webhook, Workflow, Server Script tipe DocType Event, Notification, Assignment Rule, Document Naming Rule.
- Operasi baca yang terpengaruh: GET daftar dan GET dokumen bila ada Server Script tipe Permission Query aktif.
- Otomasi nonaktif, atau untuk DocType lain, tidak boleh mengubah perilaku.

## Hasil agen penguji: rancangan tes

Fixture dasar: App dengan server Python palsu; pengguna API dengan role Quality Manager (sengaja bukan System Manager,
supaya guard yang membaca tabel otomasi dengan cek permission ketahuan); DocType uji submittable `Test Order` dengan
tabel anak `Test Order Item` dan `Test Order Log` yang ditulis `on_submit`. Sebelum otomasi disisipkan, Rust membuat
TO-00001 (draft), TO-00002 (submitted), TO-00003 (draft).

Delapan operasi tulis: (1) POST baru, (2) POST dengan `docstatus: 1`, (3) PUT ubah `customer`, (4) PUT
`docstatus: 1`, (5) PUT ubah `remarks` pada dokumen submitted, (6) PUT `docstatus: 2`, (7) DELETE, (8)
`run_doc_method`. Dua operasi baca: GET daftar dan GET dokumen. "Diteruskan" berarti Python palsu menerima method, URI,
body, dan `Authorization` yang sama persis dan database tidak berubah.

| No | Nama tes | Hasil yang diharapkan |
|---|---|---|
| 1 | `webhook_forwards_writes_and_keeps_reads_in_rust` | 8 tulis diteruskan, 2 baca dilayani Rust |
| 2 | `inactive_or_unrelated_webhooks_change_nothing` | Webhook nonaktif atau DocType lain: dilayani Rust. POST Quality Goal diteruskan (bukti fixture aktif) |
| 3 | `one_active_row_among_inactive_ones_is_enough` | satu baris aktif di antara yang nonaktif cukup |
| 4 | `every_automation_kind_forwards_every_write` | tiap jenis otomasi, dengan kolom DocType dan polaritas flag yang benar |
| 5 | `inactive_automation_of_every_kind_changes_nothing` | semua nonaktif: dilayani Rust |
| 6 | `workflow_controls_submit_and_cancel` | Workflow aktif: submit dan cancel diteruskan, `docstatus` di DB tidak berubah |
| 7 | `server_script_type_decides_what_is_affected` | hanya DocType Event dan Permission Query yang berpengaruh; tipe API, Scheduler Event, dan Workflow Task tidak |
| 8 | `without_upstream_affected_requests_are_rejected_and_nothing_is_written` | tulis ditolak, baca 200, DB tidak berubah |
| 9 | `permission_query_without_upstream_rejects_reads_only` | tanpa upstream, GET ditolak, POST dilayani |
| 10 | `parent_automation_applies_when_only_child_rows_change` | PUT yang hanya mengubah baris anak tetap diteruskan |
| 11 | `naming_rule_on_child_table_forwards_parent_writes` | Document Naming Rule pada DocType anak ikut menahan tulis induk |
| 12 | `encoded_doctype_names_and_v1_prefix_are_forwarded_verbatim` | `Test%20Order`, prefix `/api/v1`, query string, dan body form diteruskan byte per byte |
| 13 | `run_doc_method_on_doctype_with_webhook` | semua bentuk argumen (`dt`/`dn`, `docs` teks JSON, form, GET, `frappe.handler.run_doc_method`) |
| 14 | `automation_toggled_by_python_applies_to_next_request` | berkas sendiri (cache); usul ketat: segera berlaku |
| 15 | `deadlock_retry_without_automation_is_served_once` | berkas retry; tepat satu dokumen baru, tanpa penerusan |
| 16 | `automation_enabled_between_retries_is_honored` | berkas retry; perlu keputusan di bawah |
| 17 | `registry_loads_automation_doctypes` | `erpnext_server::registry()` memuat metadata tabel otomasi |
| 18 | `missing_optional_automation_table_means_none` | hanya PostgreSQL; situs lama tanpa tabel Automation Flow tidak error |

Berkas tes yang diusulkan, di `crates/frappe_http/tests/`: `common/mod.rs` (registri, App, helper HTTP, `FakePython`
yang mencatat permintaan, `seed_orders`, `snapshot`), `automation_guard.rs` (kasus 1 sampai 13 dan 18),
`automation_guard_cache.rs` (kasus 14, proses sendiri karena cache global; lihat HANDOVER bagian 7),
`automation_guard_retry.rs` (kasus 15 dan 16). Kasus 17 di modul tes `crates/erpnext_server/src/lib.rs`. Tes lama
`resource_http.rs` harus tetap hijau tanpa diubah, di kedua store.

Pola yang ditiru: registri `resource_http.rs:89-98`, upstream palsu `resource_http.rs:523-551` (perlu thread sendiri
supaya hidup melewati beberapa `block_on`), injeksi deadlock `resource_http.rs:62-75` dan `232-262`, DocType uji
`frappe_core/tests/submittable.rs` dan `doc_methods.rs`.

Kolom fixture (dari JSON Frappe `develop` 31 Des; commit belum dikunci):

| Tabel | Kolom DocType | Aktif | Nonaktif |
|---|---|---|---|
| Webhook | `webhook_doctype` | `enabled` 1 | `enabled` 0 |
| Workflow | `document_type` | `is_active` 1 | `is_active` 0 |
| Server Script | `reference_doctype` | `disabled` 0 | `disabled` 1 |
| Notification | `document_type` | `enabled` 1 | `enabled` 0 |
| Assignment Rule | `document_type` | `disabled` 0 | `disabled` 1 |
| Document Naming Rule | `document_type` | `disabled` 0 | `disabled` 1 |

Dua aturan fixture agar store memori dan PostgreSQL sama: isi flag dengan angka secara eksplisit (PostgreSQL memakai
`DEFAULT` kolom, store memori tidak), dan semua kunci fixture harus ada sebagai kolom di JSON (`PgStore::values`
membuang kunci yang bukan kolom, dan filter pada kolom yang tidak ada dianggap `false`, sehingga guard kosong diam-diam
hanya di PostgreSQL).

## Temuan yang mengubah rancangan

1. **JSON DocType tabel otomasi belum ada di repo.** Yang ada hanya `crates/frappe_core/doctypes/assignment_rule_user.json`.
   Tanpa itu tes PostgreSQL tidak membuat tabelnya, dan membaca tabel yang tidak ada memberi
   `Error::Database("table ... not found")` di PostgreSQL tetapi kosong di store memori (`pg.rs:435-453`,
   `store.rs:368-380`). Usul: ekspor JSON subset seperti `queue.rs:25` atau `custom.rs:27-30`, dimuat di
   `erpnext_server::registry()` dan di registri tes.
2. **Daftar otomasi di kontrak belum lengkap untuk Frappe `develop`.** Ada juga Automation Flow
   (`frappe/automation_engine`, dengan saklar `Automation Settings.disable_automations`), Flow Trigger, Milestone
   Tracker, dan Print Format `save_pdf_on_submit` (Stored Print). Situs lama bisa tidak punya tabelnya.
3. **Guard yang hanya melihat DocType di URL tidak menangkap dokumen efek samping.** GL Entry, Payment Ledger Entry,
   Stock Ledger Entry, dan Bin ditulis lewat `document::insert` (`erp_accounts_core/src/general_ledger.rs:755-762`,
   `erp_stock_core/src/ledger.rs`). Di Python, otomasi pada DocType itu ikut jalan saat dokumen induk disubmit. Menutup
   ini butuh guard di pipeline (`document::run`, `document.rs:88`), bukan di rute HTTP.
4. **Jalur Rust lain tetap melewati otomasi:** fungsi whitelist yang menulis (mis. `add_node`, `erp_quality/src/api.rs:84`),
   `search_link` dan `query_report.run` yang tidak menerapkan Permission Query, dan `GET .../<name>?run_method=` yang
   dilayani Rust sebagai baca biasa (`lib.rs:778-790`) padahal Python menjalankan method-nya.
5. **Penolakan harus 4xx.** `error_response_with` membuang pesan untuk 5xx (`frappe_http/src/lib.rs:629-651`).
6. **Meneruskan sesudah percobaan pertama belum bisa**: `Req` tidak menyimpan URI dan body sudah terbaca
   (`lib.rs:166-173`, `237-271`). Kasus 16 butuh permintaan mentah disimpan.
7. **Risiko tes macet:** `SharedStore` hanya punya satu store; guard yang memegang lease sambil `attempt` memanggil
   `connect()` membuat tes menunggu selamanya, dan fitur `time` tokio tidak aktif (`Cargo.toml:66`).
8. **Kontrak lebih ketat daripada Python** (aman, tetapi tes mengikat versi ketat): Permission Query hanya dipakai
   Python untuk query daftar; Document Naming Rule hanya memengaruhi penamaan; Notification "Days/Minutes Before/After"
   hanya jalan dari scheduler; Server Script di modul yang dinonaktifkan diabaikan Python.

## Keputusan yang dibutuhkan dari pemilik

1. Setuju dengan kontrak di atas, termasuk menolak (bukan diam) tanpa upstream?
2. Status dan nama `exc_type` untuk penolakan (usul penguji: 417 dengan `exc_type` baru; harus 4xx).
3. Cache: ketat (cek tiap permintaan, menambah beberapa query per tulis di jalur panas) atau TTL seperti
   `custom::Cache` (10 detik, ada jendela basi)?
4. Guard dicek sekali sebelum loop ulangan, atau tiap percobaan (kasus 16)?
5. Ruang lingkup: hanya DocType di URL, atau juga dokumen efek samping lewat pipeline (temuan 3)?
6. Kebijakan otomasi pada tabel anak selain Document Naming Rule (Python tidak memicunya; meneruskan aman tetapi tidak
   wajib).
7. Untuk Guest tanpa upstream: usul 403 lebih dulu supaya konfigurasi otomasi tidak bocor.

## Review PR #1 (`auth-token-frappe`, `3a4c683`): SETUJU DENGAN CATATAN

Agen peninjau independen, baca saja. Teks lengkap: [review-pr1-auth-token-frappe.md](review-pr1-auth-token-frappe.md).
Tidak ada temuan BLOKIR. Ia menghitung ulang vektor uji dengan rumus Python dan cocok; kunci HMAC (teks
`encryption_key` apa adanya), cara membaca `__Auth`, dan versi `hmac` 0.12.1 dengan `sha2` 0.10.9 sudah benar. CI dan
bench di `3a4c683` hijau (155 ok, 0 GAGAL).

- **PENTING, perlu keputusan pemilik:** fallback Fernet (`auth.rs:156-166`) menerima secret yang ditolak Frappe
  terbaru. Perubahan Frappe itu sudah di-backport pada 28 Des 2026 ke `version-16` (`f224552689`) dan `version-15`
  (`98ae16ad87`), jadi **situs di rilis stabil juga terkena** dan "situs lama" berarti situs yang belum update atau
  belum `bench migrate`. Token yang sama bisa mendapat 200 dari Rust dan 401 dari Python. Bukan celah masuk (secret
  yang benar tetap diperlukan), tetapi masalah migrasi tersembunyi bagi klien yang lewat Rust. Pilihan: (a) setujui
  perbedaan itu secara tertulis dan catat backport di HANDOVER; (b) batasi fallback ke situs yang `tabPatch Log`-nya
  belum memuat `frappe.patches.%.hash_user_api_secrets`.
- KECIL: 417 (bukan 401) bila `encryption_key` tidak ada; kunci commit Frappe belum punya prosedur pembaruan dan
  pilot masih rilis terbaru (`bench.yml:91`); belum ada tes untuk kunci non-Fernet dan `encryption_key` kosong; komentar
  `validate_api_key_secret` (`auth.rs:135`) belum diperbarui; HANDOVER di branch itu basi setelah merge.

## Belum selesai (agen dibatalkan sebelum menghasilkan apa pun)

- **Review PR #2 (`laporan-stok-terbatas`, `e4a3f3a`)**: belum ada. PR ini menyentuh `pg.rs`, kode yang dipakai semua
  query (urutan hasil `find`, daftar besar di PostgreSQL), jadi layak ditinjau sebelum merge. Poin yang diminta:
  kesamaan hasil dengan `stock_balance.py` dan `stock_ledger.py`, dampak ke semua pemanggil `Store::find` dan
  `Store::query`, SQL (batas 65.535 parameter, injeksi, index), dan apakah tes melemah.
- **Penelusur** (peta mekanisme Frappe yang berjalan saat insert, save, submit, cancel, delete, plus titik keputusan
  proxy di `frappe_http/src/lib.rs`): belum ada. Temuan penguji di atas sebagian menutupnya, tetapi daftar mekanisme
  lengkap beserta fungsi pemicu dan tabel penandanya belum dibuat. Pertanyaan kuncinya: setelah Rust membaca database,
  apakah permintaan masih bisa diteruskan utuh ke Python (temuan 6 menyiratkan belum).

## Worktree dan cabang

Worktree untuk sesi ini ada di `C:\Users\danar\Project\2026\erpnext-rust-wt\`: `pengaman-otomasi` (branch ini),
`review-pr1` dan `review-pr2` (detached, baca saja), dan folder `reviews\`. Worktree lain di luar sesi ini:
`C:\Users\danar\AppData\Local\Temp\opencode\uji-laporan-stok` dan `...\usulan-antrean-stok`, dan folder utama
`C:\Users\danar\Project\2026\erpnext-rust` yang saat sesi ini berada di branch `laporan-stok-terbatas`. Beberapa proses
`codex` dan `opencode` berjalan di mesin ini; jangan dua agen di folder yang sama. Hapus worktree sesi ini dengan
`git worktree remove <path>` setelah tidak dipakai.
