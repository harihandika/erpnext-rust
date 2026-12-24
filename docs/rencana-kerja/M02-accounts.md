# M02. Accounts

Analisis modul: [../modules/02-accounts.md](../modules/02-accounts.md).  
Crate: `erp_accounts_core` (fase 1), `erp_setup` (fase 1), `erp_party` (fase 2), `erp_accounts` (fase 3), `erp_stock` (fase 3), `erp_assets` (fase 4), `erp_maintenance` (fase 5), `erp_regional` (fase 5).  
Butuh crate lain selesai lebih dulu: `frappe_core`, `erp_stock_core`, `erp_transactions`.

**Jumlah tugas:** 380  
**Selesai:** 60 tugas, 147 dari 1250 poin  
**Total poin relatif:** 1250  
**Sebaran ukuran:** S 202, M 116, L 45, XL 17

| Paket | Nama | Tugas | Poin |
|---|---|---|---|
| ACC-01 | Model dan skema | 6 | 32 |
| ACC-02 | Master data | 48 | 181 |
| ACC-03 | Settings | 12 | 64 |
| ACC-04 | Logika inti (engine) | 47 | 197 |
| ACC-05 | Dokumen transaksi | 31 | 247 |
| ACC-06 | Pemetaan antar dokumen | 9 | 9 |
| ACC-07 | Laporan | 57 | 235 |
| ACC-08 | Job terjadwal dan event | 11 | 11 |
| ACC-09 | Endpoint API | 67 | 85 |
| ACC-10 | UI (bergantung keputusan frontend) | 91 | 181 |
| ACC-11 | Uji integrasi dan penerimaan modul | 1 | 8 |

## ACC-01 Model dan skema

**Kriteria selesai:** Struct Rust dibangkitkan dari JSON DocType (termasuk child table); tabel kompatibel dengan skema `tab<DocType>`; round-trip baca/tulis lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| ACC-01-001 | selesai | Model 98 DocType (45 child table) untuk `erp_accounts_core` | L | 1 | `erp_accounts_core` | FRM-02-002, FRM-03-002 | erp_accounts_core: struct 98 DocType dibangkitkan; tabel PostgreSQL dan round-trip semua DocType non-Single lulus. Penamaan autoincrement belum didukung pipe... |
| ACC-01-002 | selesai | Model 1 DocType (1 child table) untuk `erp_setup` | S | 1 | `erp_setup` | FRM-02-002, FRM-03-002 | Struct dibangkitkan di crates/erp_setup/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| ACC-01-003 | selesai | Model 2 DocType (2 child table) untuk `erp_party` | S | 2 | `erp_party` | FRM-02-002, FRM-03-002 | Struct dibangkitkan di crates/erp_party/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| ACC-01-004 | selesai | Model 85 DocType (47 child table) untuk `erp_accounts` | XL | 3 | `erp_accounts` | FRM-02-002, FRM-03-002 | Struct dibangkitkan di crates/erp_accounts/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| ACC-01-005 | selesai | Model 3 DocType (3 child table) untuk `erp_stock` | S | 3 | `erp_stock` | FRM-02-002, FRM-03-002 | Struct dibangkitkan di crates/erp_stock/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| ACC-01-006 | selesai | Model 1 DocType (1 child table) untuk `erp_regional` | S | 5 | `erp_regional` | FRM-02-002, FRM-03-002 | Struct dibangkitkan di crates/erp_regional/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |

## ACC-02 Master data

**Kriteria selesai:** Validasi, naming, default, dan permission sama dengan Python; hook controller diport; tes Python DocType ini diport dan lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| ACC-02-001 | dikerjakan | Master (pohon): Account | L | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002, FRM-03-005 | Autoname, pohon, validasi induk/akar/grup/ledger/mata uang/nomor/beku, penurunan report/root type: controllers.rs, tests/ledger.rs (memory+PG). Belum: sinkro... |
| ACC-02-002 | dikerjakan | Master: Account Category | S | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | Controller Account Category dan pembuatan otomatis dari bagan. Belum: pembaruan formula Financial Report Row saat rename. |
| ACC-02-003 | - | Master: Accounting Dimension | M | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | 486 baris controller, 257 baris tes; child: Accounting Dimension Detail |
| ACC-02-004 | dikerjakan | Master: Accounting Dimension Filter | M | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | Validasi akun dan fieldname: masters.rs; tests/ledger.rs (memory+PG). Belum: penerapan filter saat posting GL. |
| ACC-02-005 | selesai | Master: Accounting Period | M | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | Autoname, overlap, tanggal; dipakai posting GL: controllers.rs, tests/ledger.rs (memory+PG). Belum: bootstrap closed_documents otomatis (before_insert). 23 D... |
| ACC-02-006 | dikerjakan | Master: Bank | S | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | Controller terdaftar. Belum: hapus contact/address, uji khusus. |
| ACC-02-007 | dikerjakan | Master: Bank Account | M | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | Autoname, validasi akun company, default tunggal, hapus saldo: masters.rs, tests/ledger.rs (memory+PG). Belum: hapus contact/address, helper party bank account. |
| ACC-02-008 | selesai | Master: Bank Account Balance | S | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | Validasi rekening company dan tanggal unik: masters.rs, tests/ledger.rs (memory+PG). Catatan: index unik DB belum dibuat (on_doctype_update). |
| ACC-02-009 | selesai | Master: Bank Account Subtype | S | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | Tanpa logika di Python; CRUD diuji: controllers.rs, tests/ledger.rs (memory+PG). |
| ACC-02-010 | selesai | Master: Bank Account Type | S | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | Tanpa logika di Python; CRUD diuji: controllers.rs, tests/ledger.rs (memory+PG). |
| ACC-02-011 | - | Master: Bank Statement Import | L | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | 466 baris controller, 412 baris tes |
| ACC-02-012 | - | Master: Bank Statement Import Log | XL | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | 1413 baris controller, 949 baris tes; child: Bank Statement Import Log Column Map |
| ACC-02-013 | dikerjakan | Master: Bank Transaction Rule | M | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | 24 Des 2026 (sesi accounts): `2548d6c` \| ACC-05-023 Process Payment Reconciliation (sinkron saat dipicu), ACC-02-013 Bank Transaction Rule (regex ditolak), A... |
| ACC-02-014 | dikerjakan | Master: Bisect Nodes | S | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | Controller terdaftar (tanpa logika di Python). Belum diuji khusus. |
| ACC-02-015 | - | Master: Cheque Print Template | M | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | 282 baris controller, 191 baris tes |
| ACC-02-016 | dikerjakan | Master (pohon): Cost Center | M | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002, FRM-03-005 | Autoname, pohon, validasi: controllers.rs, tests/ledger.rs (memory+PG). Belum: konversi grup/ledger whitelisted, rename bernomor, alokasi. |
| ACC-02-017 | selesai | Master: Coupon Code | M | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | Autoname/kode kupon dan validasi: masters.rs, tests/ledger.rs (memory+PG). |
| ACC-02-018 | dikerjakan | Master: Dunning Type | M | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | Autoname dan validasi: masters.rs, tests/ledger.rs (memory+PG). Belum: validasi template Jinja pada isi surat. |
| ACC-02-019 | selesai | Master: Finance Book | S | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | Tanpa logika di Python; CRUD diuji: controllers.rs, tests/ledger.rs (memory+PG). |
| ACC-02-020 | - | Master: Financial Report Template | L | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | 201 baris controller, 3236 baris tes; child: Financial Report Row |
| ACC-02-021 | dikerjakan | Master: Fiscal Year | M | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | Validasi tanggal/overlap dan get_fiscal_year: controllers.rs, tests/ledger.rs (memory+PG). Belum: auto_create_fiscal_year (scheduler). |
| ACC-02-022 | selesai | Master: Item Tax Template | M | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | Autoname dan validasi akun pajak: masters.rs, tests/ledger.rs (memory+PG). |
| ACC-02-023 | selesai | Master: Journal Entry Template | S | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | Validasi party dan company akun: masters.rs, tests/ledger.rs (memory+PG). |
| ACC-02-024 | dikerjakan | Master: Ledger Health | S | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | Controller terdaftar. Belum: update_ledger_health, uji khusus. |
| ACC-02-025 | - | Master: Ledger Merge | S | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | 105 baris controller, 115 baris tes; child: Ledger Merge Accounts |
| ACC-02-026 | dikerjakan | Master: Loyalty Point Entry | S | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | Controller terdaftar. Belum: query saldo poin, uji khusus. |
| ACC-02-027 | dikerjakan | Master: Loyalty Program | M | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | Validasi tier terendah: masters.rs; tests/ledger.rs (memory+PG). Belum: perolehan/penukaran poin. |
| ACC-02-028 | selesai | Master: Mode of Payment | M | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | Validasi akun/company ganda/POS: controllers.rs, tests/ledger.rs (memory+PG). |
| ACC-02-029 | selesai | Master: Monthly Distribution | S | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | Total persentase 100%: controllers.rs, tests/ledger.rs (memory+PG). Helper distribusi per periode dipakai modul Budget, ikut saat itu. |
| ACC-02-030 | dikerjakan | Master: POS Profile | M | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | 24 Des 2026 (sesi accounts): Master \| ACC-02-030 POS Profile (tanpa default user `is_pos`), ACC-02-034 validasi Pricing Rule |
| ACC-02-031 | selesai | Master: Party Link | S | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | Validasi Party Link: controllers.rs, tests/ledger.rs (memory+PG). |
| ACC-02-032 | selesai | Master: Payment Term | S | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | Tanpa logika di Python; CRUD diuji: controllers.rs, tests/ledger.rs (memory+PG). |
| ACC-02-033 | selesai | Master: Payment Terms Template | S | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | Porsi 100% dan term ganda: controllers.rs, tests/ledger.rs (memory+PG). |
| ACC-02-034 | dikerjakan | Master: Pricing Rule | XL | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | 24 Des 2026 (sesi accounts): Master \| ACC-02-030 POS Profile (tanpa default user `is_pos`), ACC-02-034 validasi Pricing Rule |
| ACC-02-035 | dikerjakan | Master: Process Payment Reconciliation Log | S | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | Controller terdaftar (tanpa logika di Python). Belum diuji khusus. |
| ACC-02-036 | - | Master: Process Statement Of Accounts | L | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | 618 baris controller, 378 baris tes; child: PSOA Cost Center, PSOA Project, Process Statement Of Accounts CC, Process Statement Of Accounts Customer |
| ACC-02-037 | - | Master: Promotional Scheme | L | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | 516 baris controller, 414 baris tes; child: Campaign Item, Customer Group Item, Customer Item, Pricing Rule Brand, Pricing Rule Item Code, Pricing Rule Item ... |
| ACC-02-038 | selesai | Master: Purchase Taxes and Charges Template | S | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | Autoname, default tunggal, tax category unik, validasi baris pajak/inclusive: masters.rs, tests/ledger.rs (memory+PG). |
| ACC-02-039 | selesai | Master: Sales Taxes and Charges Template | S | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | Autoname, default tunggal, tax category unik, validasi baris pajak/inclusive: masters.rs, tests/ledger.rs (memory+PG). |
| ACC-02-040 | selesai | Master: Share Type | S | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | Tanpa logika di Python; CRUD diuji: controllers.rs, tests/ledger.rs (memory+PG). |
| ACC-02-041 | dikerjakan | Master: Shareholder | S | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | Larangan ubah saldo, amount, larangan hapus: masters.rs, tests/ledger.rs (memory+PG). Belum: flag from_share_transfer (bersama Share Transfer), hapus contact... |
| ACC-02-042 | dikerjakan | Master: Shipping Rule | M | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | Validasi kondisi dan amount_for: masters.rs, tests/ledger.rs (memory+PG). Belum: apply ke dokumen transaksi. |
| ACC-02-043 | - | Master: Subscription | L | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | 1067 baris controller, 1276 baris tes; child: Subscription Plan Detail |
| ACC-02-044 | dikerjakan | Master: Subscription Plan | M | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | Validasi interval: masters.rs, tests/ledger.rs (memory+PG). Belum: get_plan_rate (butuh Price List). |
| ACC-02-045 | selesai | Master: Tax Category | S | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | Tanpa logika di Python; CRUD diuji: controllers.rs, tests/ledger.rs (memory+PG). |
| ACC-02-046 | dikerjakan | Master: Tax Rule | M | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | Validasi (termasuk konflik rentang tanggal): masters.rs, tests/ledger.rs (memory+PG). Belum: get_tax_template/get_party_details. |
| ACC-02-047 | dikerjakan | Master: Tax Withholding Category | XL | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | Validasi tanggal/akun/threshold: masters.rs; tests/ledger.rs (memory+PG). Belum: perhitungan pemotongan (TaxWithholdingDetails). |
| ACC-02-048 | dikerjakan | Master: Tax Withholding Group | S | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | Controller terdaftar (tanpa logika di Python). Belum diuji CRUD khusus. |

## ACC-03 Settings

**Kriteria selesai:** Nilai default dan validasi sama dengan Python; dibaca lewat API settings `frappe_core`.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| ACC-03-001 | dikerjakan | Settings: Accounts Settings | M | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002 | Validasi Accounts Settings: settings.rs, tests/ledger.rs (memory+PG). Belum: property setter penyembunyi form, jadwal auto reconcile. |
| ACC-03-002 | selesai | Settings: Bank Clearance | M | 3 | `erp_accounts` | ACC-01-004, FRM-04-002 | 23 Des 2026 (sesi accounts): `get_payment_entries` dan `update_clearance_date`, kini diekspos sebagai metode dengan `docs`/`doc`. Tes: `tests/banking.rs`. |
| ACC-03-003 | dikerjakan | Settings: Bank Reconciliation Tool | XL | 3 | `erp_accounts` | ACC-01-004, FRM-04-002 | 23 Des 2026 (sesi accounts): Pencocokan voucher, rekonsiliasi, auto reconcile, buat Journal/Payment Entry dan internal transfer (satuan dan massal), pencaria... |
| ACC-03-004 | dikerjakan | Settings: Bisect Accounting Statements | M | 3 | `erp_accounts` | ACC-01-004, FRM-04-002 | 24 Des 2026 (sesi accounts): Alat bantu \| ACC-03-004 Bisect Accounting Statements, ACC-03-006 Currency Exchange Settings (tanpa cek penyedia lewat HTTP), ACC... |
| ACC-03-005 | - | Settings: Chart of Accounts Importer | M | 3 | `erp_accounts` | ACC-01-004, FRM-04-002 | 550 baris controller, 112 baris tes |
| ACC-03-006 | dikerjakan | Settings: Currency Exchange Settings | M | 3 | `erp_accounts` | ACC-01-004, FRM-04-002 | 24 Des 2026 (sesi accounts): Alat bantu \| ACC-03-004 Bisect Accounting Statements, ACC-03-006 Currency Exchange Settings (tanpa cek penyedia lewat HTTP), ACC... |
| ACC-03-007 | selesai | Settings: Ledger Health Monitor | S | 3 | `erp_accounts` | ACC-01-004, FRM-04-002 | Tanpa logika di Python; simpan dan baca diuji: crates/erp_accounts/tests/settings.rs (memory+PG). |
| ACC-03-008 | dikerjakan | Settings: Opening Invoice Creation Tool | M | 3 | `erp_accounts` | ACC-01-004, FRM-04-002 | 24 Des 2026 (sesi accounts): `faf6ee9` \| ACC-03-008 Opening Invoice Creation Tool (satu transaksi, sinkron; dimensi tambahan belum) |
| ACC-03-009 | dikerjakan | Settings: POS Settings | M | 3 | `erp_accounts` | ACC-01-004, FRM-04-002 | 24 Des 2026 (sesi accounts): Alat bantu \| ACC-03-004 Bisect Accounting Statements, ACC-03-006 Currency Exchange Settings (tanpa cek penyedia lewat HTTP), ACC... |
| ACC-03-010 | dikerjakan | Settings: Payment Reconciliation | XL | 3 | `erp_accounts` | ACC-01-004, FRM-04-002 | 23 Des 2026 (sesi accounts): Payment Entry terhadap Sales/Purchase Invoice: ambil data, alokasi, validasi, rekonsiliasi (referensi ditambahkan, Payment Ledge... |
| ACC-03-011 | selesai | Settings: Pegged Currencies | S | 3 | `erp_accounts` | ACC-01-004, FRM-04-002 | Tanpa logika di Python; simpan dan baca diuji: crates/erp_accounts/tests/settings.rs (memory+PG). |
| ACC-03-012 | selesai | Settings: Subscription Settings | S | 3 | `erp_accounts` | ACC-01-004, FRM-04-002 | Tanpa logika di Python; simpan dan baca diuji: crates/erp_accounts/tests/settings.rs (memory+PG). |

## ACC-04 Logika inti (engine)

**Kriteria selesai:** Fungsi publik diport dengan unit test; untuk perhitungan uang/stok ada golden test yang dibandingkan dengan output Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| ACC-04-001 | - | Port `accounts/utils.py` | XL | 1 | `erp_accounts_core` | ACC-01-001 | 3155 baris Python |
| ACC-04-002 | - | Port `accounts/doctype/financial_report_template/financial_report_engine.py` | XL | 1 | `erp_accounts_core` | ACC-01-001 | 2082 baris Python |
| ACC-04-003 | - | Port `accounts/party.py` | L | 2 | `erp_party` | ACC-01-003 | 1276 baris Python |
| ACC-04-004 | dikerjakan | Port `accounts/doctype/purchase_invoice/services/gl_composer.py` | L | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | GL utang, pajak, beban, pembulatan di erp_accounts::purchase_invoice. Belum: stok, aset, valuation tax, internal transfer. |
| ACC-04-005 | - | Port `accounts/services/child_item_update.py` | L | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | 1031 baris Python |
| ACC-04-006 | dikerjakan | Port `accounts/doctype/sales_invoice/services/gl_composer.py` | L | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | GL piutang, pajak, item, pembulatan di erp_accounts::sales_invoice. Belum: aset, internal transfer, diskon akuntansi, POS, loyalty, write off, SDBNB. |
| ACC-04-007 | dikerjakan | Port `accounts/deferred_revenue.py` | L | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | 24 Des 2026 (sesi accounts): `9ee1801`, `7666bb3` \| Deferred revenue/expense: ACC-05-022, ACC-04-007, ACC-04-045, ACC-08-008 (tanpa savepoint per posting dan... |
| ACC-04-008 | dikerjakan | Port `accounts/general_ledger.py` | L | 1 | `erp_accounts_core` | ACC-01-001 | general_ledger.rs: proses peta GL, gabung, balik negatif, round off, cek akun nonaktif/periode/beku/PCV, pembalikan, Payment Ledger, controller GL Entry/PLE;... |
| ACC-04-009 | - | Port `accounts/doctype/sales_invoice/mapper.py` | L | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | 748 baris Python |
| ACC-04-010 | - | Port `accounts/doctype/financial_report_template/financial_report_validation.py` | L | 1 | `erp_accounts_core` | ACC-01-001 | 707 baris Python |
| ACC-04-011 | dikerjakan | Port `accounts/services/advances.py` | M | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | 24 Des 2026 (sesi accounts): Uang muka invoice \| Tabel `advances` Sales/Purchase Invoice: `allocate_advances_automatically`, alokasi dari Payment Entry (sisa... |
| ACC-04-012 | - | Port `accounts/services/taxes.py` | M | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | 534 baris Python |
| ACC-04-013 | - | Port `accounts/doctype/sales_invoice/services/pos.py` | M | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | 510 baris Python |
| ACC-04-014 | - | Port `accounts/services/payment_schedule.py` | M | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | 474 baris Python |
| ACC-04-015 | - | Port `accounts/default_accounts.py` | M | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | 387 baris Python |
| ACC-04-016 | selesai | Port `accounts/doctype/account/chart_of_accounts/verified/standard_chart_of_accounts_with_account_number.py` | M | 1 | `erp_accounts_core` | ACC-01-001 | Data bagan standar bernomor di erp_accounts_core/charts. Akun yang dibuat identik dengan create_charts Python (tests/chart.rs, memory+PG). |
| ACC-04-017 | - | Port `accounts/doctype/journal_entry/mapper.py` | M | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | 328 baris Python |
| ACC-04-018 | - | Port `accounts/doctype/payment_entry/services/gl_composer.py` | M | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | 323 baris Python |
| ACC-04-019 | dikerjakan | Port `accounts/doctype/account/chart_of_accounts/chart_of_accounts.py` | M | 1 | `erp_accounts_core` | ACC-01-001 | erp_accounts_core::chart::create_chart. Akun yang dibuat identik dengan create_charts Python (tests/chart.rs, memory+PG). Belum: bagan per negara, dari compa... |
| ACC-04-020 | dikerjakan | Port `accounts/doctype/payment_entry/record_payment.py` | M | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | 24 Des 2026 (sesi accounts): Record Payment \| ACC-04-020 dan ACC-09-038 (satu mata uang, tanpa diskon dan surel) |
| ACC-04-021 | - | Port `accounts/services/base_gl_composer.py` | M | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | 285 baris Python |
| ACC-04-022 | - | Port `accounts/services/party_validation.py` | M | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | 282 baris Python |
| ACC-04-023 | - | Port `accounts/doctype/sales_invoice/services/fixed_assets.py` | M | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | 251 baris Python |
| ACC-04-024 | - | Port `accounts/doctype/journal_entry/services/reference_validator.py` | M | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | 243 baris Python |
| ACC-04-025 | - | Port `accounts/test/accounts_mixin.py` | M | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | 233 baris Python |
| ACC-04-026 | - | Port `accounts/services/internal_transfer.py` | M | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | 227 baris Python |
| ACC-04-027 | - | Port `accounts/doctype/sales_invoice/services/timesheet_billing.py` | M | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | 217 baris Python |
| ACC-04-028 | - | Port `accounts/services/exchange_gain_loss.py` | M | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | 213 baris Python |
| ACC-04-029 | - | Port `accounts/services/billing_validation.py` | M | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | 212 baris Python |
| ACC-04-030 | - | Port `accounts/doctype/purchase_invoice/services/expense_account.py` | M | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | 208 baris Python |
| ACC-04-031 | - | Port `accounts/doctype/journal_entry/services/asset_service.py` | M | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | 207 baris Python |
| ACC-04-032 | selesai | Port `accounts/doctype/account/chart_of_accounts/verified/standard_chart_of_accounts.py` | M | 1 | `erp_accounts_core` | ACC-01-001 | Data bagan standar di erp_accounts_core/charts. Akun yang dibuat identik dengan create_charts Python (tests/chart.rs, memory+PG). |
| ACC-04-033 | - | Port `accounts/bulk_payment.py` | M | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | 201 baris Python |
| ACC-04-034 | - | Port `accounts/services/gl_validator.py` | M | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | 187 baris Python |
| ACC-04-035 | - | Port `accounts/doctype/bank_transaction/auto_match_party.py` | M | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | 175 baris Python |
| ACC-04-036 | - | Port `accounts/doctype/sales_invoice/services/loyalty.py` | M | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | 172 baris Python |
| ACC-04-037 | - | Port `accounts/custom/address.py` | M | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | 159 baris Python |
| ACC-04-038 | - | Port `accounts/doctype/purchase_invoice/mapper.py` | S | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | 143 baris Python |
| ACC-04-039 | - | Port `accounts/doctype/sales_invoice/services/status.py` | S | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | 141 baris Python |
| ACC-04-040 | selesai | Port `accounts/dashboard_chart_source/account_balance_timeline/account_balance_timeline.py` | S | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | 24 Des 2026 (sesi accounts): Endpoint kecil \| Account Balance Timeline (ACC-04-040, ACC-09-003), `get_billing_heatmap`, `calculate_difference_on_allocation_c... |
| ACC-04-041 | - | Port `accounts/doctype/purchase_invoice/services/billing_status.py` | S | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | 120 baris Python |
| ACC-04-042 | - | Port `accounts/doctype/journal_entry/services/gl_composer.py` | S | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | 105 baris Python |
| ACC-04-043 | - | Port `accounts/doctype/sales_invoice/services/inter_company.py` | S | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | 97 baris Python |
| ACC-04-044 | - | Port `accounts/doctype/bank_transaction/bank_transaction_upload.py` | S | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | 96 baris Python |
| ACC-04-045 | dikerjakan | Port `accounts/services/deferred_accounting.py` | S | 3 | `erp_accounts` | ACC-01-004, TRX-04-001 | 24 Des 2026 (sesi accounts): `9ee1801`, `7666bb3` \| Deferred revenue/expense: ACC-05-022, ACC-04-007, ACC-04-045, ACC-08-008 (tanpa savepoint per posting dan... |
| ACC-04-046 | - | Port 9 file utilitas kecil | S | 3 | `erp_accounts` | ACC-01-004 | 129 baris Python |
| ACC-04-047 | - | Port 19 file utilitas kecil | M | 1 | `erp_accounts_core` | ACC-01-001 | 237 baris Python |

## ACC-05 Dokumen transaksi

**Kriteria selesai:** Siklus Draft -> Submit -> Cancel -> Amend berjalan; posting GL/stok (bila ada) identik dengan Python pada data uji (differential test); status dokumen sumber ikut ter-update; tes Python diport dan lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| ACC-05-001 | selesai | Transaksi: Account Closing Balance | M | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002, ACC-04-001, ACC-04-002 | 23 Des 2026 (sesi accounts): Controller (kosong, seperti Python) dan pembuatan baris saat PCV submit: digabung dengan saldo PCV sebelumnya, kunci (akun, mata... |
| ACC-05-002 | dikerjakan | Transaksi: Advance Payment Ledger Entry | S | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002, ACC-04-001, ACC-04-002 | 24 Des 2026 (sesi accounts): Advance Payment Ledger \| ACC-05-002: entri uang muka dari alokasi order di Payment Entry, dilepas saat batal (Journal Entry belu... |
| ACC-05-003 | dikerjakan | Transaksi: Bank Guarantee | S | 3 | `erp_accounts` | ACC-01-004, FRM-04-002, ACC-04-004, ACC-04-005 | 24 Des 2026 (sesi accounts): `8af3e19` \| ACC-05-030 Share Transfer, ACC-05-003 Bank Guarantee (+ `get_voucher_details`), ACC-05-006 Cashier Closing |
| ACC-05-004 | dikerjakan | Transaksi: Bank Transaction | L | 3 | `erp_accounts` | ACC-01-004, FRM-04-002, ACC-04-004, ACC-04-005 | 23 Des 2026 (sesi accounts): Controller: alokasi, fee, status, validasi duplikat/mata uang, lepas saat voucher dibatalkan. **Belum:** pencocokan pihak fuzzy ... |
| ACC-05-005 | selesai | Transaksi: Budget | L | 3 | `erp_accounts` | ACC-01-004, FRM-04-002, ACC-04-004, ACC-04-005 | 24 Des 2026 (sesi accounts): Validasi (budget against, jumlah, tahun buku/company, tanggal, duplikat, akun, applicable_for, pengeluaran yang sudah ada), alok... |
| ACC-05-006 | dikerjakan | Transaksi: Cashier Closing | S | 3 | `erp_accounts` | ACC-01-004, FRM-04-002, ACC-04-004, ACC-04-005 | 24 Des 2026 (sesi accounts): `8af3e19` \| ACC-05-030 Share Transfer, ACC-05-003 Bank Guarantee (+ `get_voucher_details`), ACC-05-006 Cashier Closing |
| ACC-05-007 | selesai | Transaksi: Cost Center Allocation | M | 3 | `erp_accounts` | ACC-01-004, FRM-04-002, ACC-04-004, ACC-04-005 | 23 Des 2026 (sesi accounts): Semua validasi Python; pembagian GL per persentase (pembulatan kumulatif) di `process_gl_map` untuk voucher selain PCV. Tes: `te... |
| ACC-05-008 | dikerjakan | Transaksi: Dunning | L | 3 | `erp_accounts` | ACC-01-004, FRM-04-002, ACC-04-004, ACC-04-005 | 24 Des 2026 (sesi accounts): Controller (validasi, bunga, biaya, total, status, superseded), pembaruan status saat Payment Entry. **Belum:** `set_party_detai... |
| ACC-05-009 | dikerjakan | Transaksi: Exchange Rate Revaluation | L | 3 | `erp_accounts` | ACC-01-004, FRM-04-002, ACC-04-004, ACC-04-005 | 23 Des 2026 (sesi accounts): Saldo akun valuta asing dari GL, dokumen (submit/cancel), jurnal revaluasi, jurnal saldo nol, jurnal pembalik. **Beda dari Pytho... |
| ACC-05-010 | dikerjakan | Transaksi: GL Entry | M | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002, ACC-04-001, ACC-04-002 | Controller GL Entry (validasi akun, party, cost center, mata uang, saldo, beku, tahun buku) di general_ledger.rs; tests/ledger.rs. Belum: validasi dimensi, o... |
| ACC-05-011 | selesai | Transaksi: Invoice Discounting | M | 3 | `erp_accounts` | ACC-01-004, FRM-04-002, ACC-04-004, ACC-04-005, TRX-04-001 | 24 Des 2026 (sesi accounts): `24d4af9` \| ACC-05-011 (GL, status Sanctioned/Disbursed/Settled dari Journal Entry, akun piutang diskonto) dan ACC-09-028 endpoi... |
| ACC-05-012 | dikerjakan | Transaksi: Journal Entry | XL | 3 | `erp_accounts` | ACC-01-004, FRM-04-002, ACC-04-004, ACC-04-005, TRX-04-001 | erp_accounts::journal_entry: validasi, multi mata uang, submit ke GL/Payment Ledger, cancel, amend; tests/journal_entry.rs (memory+PG). Belum: referensi invo... |
| ACC-05-013 | dikerjakan | Transaksi: POS Closing Entry | L | 3 | `erp_accounts` | ACC-01-004, FRM-04-002, ACC-04-004, ACC-04-005 | 24 Des 2026 (sesi accounts): `e7a1a33` \| ACC-05-016 POS Opening Entry, ACC-05-013 POS Closing Entry (mode Sales Invoice); `get_invoices`, `get_cashiers` (bag... |
| ACC-05-014 | dikerjakan | Transaksi: POS Invoice | XL | 3 | `erp_accounts` | ACC-01-004, FRM-04-002, ACC-04-004, ACC-04-005 | 24 Des 2026 (sesi accounts): Mode POS Invoice \| ACC-05-014 POS Invoice, ACC-05-015 Merge Log, POS Closing Entry mode POS Invoice (Sales Invoice gabungan). Be... |
| ACC-05-015 | dikerjakan | Transaksi: POS Invoice Merge Log | L | 3 | `erp_accounts` | ACC-01-004, FRM-04-002, ACC-04-004, ACC-04-005 | 24 Des 2026 (sesi accounts): Mode POS Invoice \| ACC-05-014 POS Invoice, ACC-05-015 Merge Log, POS Closing Entry mode POS Invoice (Sales Invoice gabungan). Be... |
| ACC-05-016 | dikerjakan | Transaksi: POS Opening Entry | M | 3 | `erp_accounts` | ACC-01-004, FRM-04-002, ACC-04-004, ACC-04-005 | 24 Des 2026 (sesi accounts): `e7a1a33` \| ACC-05-016 POS Opening Entry, ACC-05-013 POS Closing Entry (mode Sales Invoice); `get_invoices`, `get_cashiers` (bag... |
| ACC-05-017 | dikerjakan | Transaksi: Payment Entry | XL | 3 | `erp_accounts` | ACC-01-004, FRM-04-002, ACC-04-004, ACC-04-005, TRX-04-001 | erp_accounts::payment_entry: Receive/Pay mata uang company dengan alokasi invoice, GL, outstanding/status, cancel; tests/invoice_payment.rs. Belum: Internal ... |
| ACC-05-018 | dikerjakan | Transaksi: Payment Ledger Entry | M | 1 | `erp_accounts_core` | ACC-01-001, FRM-04-002, ACC-04-001, ACC-04-002 | Controller Payment Ledger Entry dan pembuatan/delink di general_ledger.rs; tests/ledger.rs. Belum: validasi dimensi, party frozen, on_update outstanding per ... |
| ACC-05-019 | dikerjakan | Transaksi: Payment Order | L | 3 | `erp_accounts` | ACC-01-004, FRM-04-002, ACC-04-004, ACC-04-005 | 24 Des 2026 (sesi accounts): `7d97702`, `b32ec3d` \| ACC-05-019 tipe Payment Request, ACC-06-005 `make_payment_order`, `make_payment_records` (tanpa pemecahan... |
| ACC-05-020 | dikerjakan | Transaksi: Payment Request | XL | 3 | `erp_accounts` | ACC-01-004, FRM-04-002, ACC-04-004, ACC-04-005 | 24 Des 2026 (sesi accounts): `4bd940f` \| ACC-05-020 Payment Request (validasi, status, Payment Entry, `make_payment_request`, `make_payment_entry`), `get_pay... |
| ACC-05-021 | selesai | Transaksi: Period Closing Voucher | L | 3 | `erp_accounts` | ACC-01-004, FRM-04-002, ACC-04-004, ACC-04-005, TRX-04-001 | 23 Des 2026 (sesi accounts): Validasi tanggal, PCV sebelumnya, tanggal masa depan, akun penutup (root type, company, grup, nonaktif, beku, mata uang), freezi... |
| ACC-05-022 | dikerjakan | Transaksi: Process Deferred Accounting | M | 3 | `erp_accounts` | ACC-01-004, FRM-04-002, ACC-04-004, ACC-04-005, TRX-04-001 | 24 Des 2026 (sesi accounts): `9ee1801`, `7666bb3` \| Deferred revenue/expense: ACC-05-022, ACC-04-007, ACC-04-045, ACC-08-008 (tanpa savepoint per posting dan... |
| ACC-05-023 | dikerjakan | Transaksi: Process Payment Reconciliation | L | 3 | `erp_accounts` | ACC-01-004, FRM-04-002, ACC-04-004, ACC-04-005 | 24 Des 2026 (sesi accounts): `2548d6c` \| ACC-05-023 Process Payment Reconciliation (sinkron saat dipicu), ACC-02-013 Bank Transaction Rule (regex ditolak), A... |
| ACC-05-024 | - | Transaksi: Process Period Closing Voucher | L | 3 | `erp_accounts` | ACC-01-004, FRM-04-002, ACC-04-004, ACC-04-005, TRX-04-001 | 670 baris controller, 462 baris tes; posting GL; child: Process Period Closing Voucher Detail |
| ACC-05-025 | dikerjakan | Transaksi: Process Subscription | S | 3 | `erp_accounts` | ACC-01-004, FRM-04-002, ACC-04-004, ACC-04-005 | 24 Des 2026 (sesi accounts): `0b40af8` \| Subscription (periode, status, invoice, batal/mulai ulang), ACC-05-025 Process Subscription, ACC-08-006 job `create_... |
| ACC-05-026 | dikerjakan | Transaksi: Purchase Invoice | XL | 3 | `erp_accounts` | ACC-01-004, FRM-04-002, ACC-04-004, ACC-04-005, TRX-04-005 | erp_accounts::purchase_invoice: pembelian tanpa stok, pajak tambah/potong, GL utang/beban/pajak/pembulatan, outstanding, cancel, bayar lewat Payment Entry; t... |
| ACC-05-027 | dikerjakan | Transaksi: Repost Accounting Ledger | L | 3 | `erp_accounts` | ACC-01-004, FRM-04-002, ACC-04-004, ACC-04-005, TRX-04-001 | 24 Des 2026 (sesi accounts): `272a994`…`4213564` \| ACC-05-031 Unreconcile Payment + ACC-09-062; ACC-05-028 Repost Payment Ledger + ACC-09-054; ACC-05-027 Rep... |
| ACC-05-028 | dikerjakan | Transaksi: Repost Payment Ledger | M | 3 | `erp_accounts` | ACC-01-004, FRM-04-002, ACC-04-004, ACC-04-005, TRX-04-001 | 24 Des 2026 (sesi accounts): `272a994`…`4213564` \| ACC-05-031 Unreconcile Payment + ACC-09-062; ACC-05-028 Repost Payment Ledger + ACC-09-054; ACC-05-027 Rep... |
| ACC-05-029 | dikerjakan | Transaksi: Sales Invoice | XL | 3 | `erp_accounts` | ACC-01-004, FRM-04-002, ACC-04-004, ACC-04-005, TRX-04-005 | erp_accounts::sales_invoice: penjualan tanpa stok, taxes_and_totals, GL piutang/pajak/pendapatan/pembulatan, outstanding dan status, cancel; tests/invoice_pa... |
| ACC-05-030 | dikerjakan | Transaksi: Share Transfer | M | 3 | `erp_accounts` | ACC-01-004, FRM-04-002, ACC-04-004, ACC-04-005 | 24 Des 2026 (sesi accounts): `8af3e19` \| ACC-05-030 Share Transfer, ACC-05-003 Bank Guarantee (+ `get_voucher_details`), ACC-05-006 Cashier Closing |
| ACC-05-031 | dikerjakan | Transaksi: Unreconcile Payment | L | 3 | `erp_accounts` | ACC-01-004, FRM-04-002, ACC-04-004, ACC-04-005 | 24 Des 2026 (sesi accounts): `272a994`…`4213564` \| ACC-05-031 Unreconcile Payment + ACC-09-062; ACC-05-028 Repost Payment Ledger + ACC-09-054; ACC-05-027 Rep... |

## ACC-06 Pemetaan antar dokumen

**Kriteria selesai:** Pemetaan berbasis metadata (dokumen generik), tanpa dependensi crate ke modul sumber; hasil sama dengan `get_mapped_doc` Python untuk data uji.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| ACC-06-001 | selesai | `create_dunning`: ? -> ? | S | 3 | `erp_accounts` | FRM-04-002 | 23 Des 2026 (sesi accounts): Mapper Sales Invoice ke Dunning (hanya termin yang lewat jatuh tempo), endpoint whitelist dengan cek read invoice dan create Dun... |
| ACC-06-002 | dikerjakan | `make_inter_company_transaction`: ? -> ? | S | 3 | `erp_accounts` | FRM-04-002 | 24 Des 2026 (sesi accounts): `7328cbd` \| ACC-06-002 transaksi antar company, 06-006 Purchase Receipt, 06-007 Stock Entry, 06-008 Delivery Note, 06-009 Mainte... |
| ACC-06-003 | dikerjakan | `map_reverse_journal_entry`: Journal Entry -> Journal Entry | S | 3 | `erp_accounts` | FRM-04-002, ACC-05-012 | 24 Des 2026 (sesi accounts): `22149a9` dan sesudahnya \| ACC-05-019 Payment Order (tipe Payment Entry), ACC-06-004 `make_payment_order`, ACC-06-003 jurnal pem... |
| ACC-06-004 | dikerjakan | `make_payment_order`: Payment Entry -> Payment Order | S | 3 | `erp_accounts` | FRM-04-002, ACC-05-017, ACC-05-019 | 24 Des 2026 (sesi accounts): `22149a9` dan sesudahnya \| ACC-05-019 Payment Order (tipe Payment Entry), ACC-06-004 `make_payment_order`, ACC-06-003 jurnal pem... |
| ACC-06-005 | dikerjakan | `make_payment_order`: Payment Request -> Payment Order | S | 3 | `erp_accounts` | FRM-04-002, ACC-05-020, ACC-05-019 | 24 Des 2026 (sesi accounts): `7d97702`, `b32ec3d` \| ACC-05-019 tipe Payment Request, ACC-06-005 `make_payment_order`, `make_payment_records` (tanpa pemecahan... |
| ACC-06-006 | dikerjakan | `make_purchase_receipt`: Purchase Invoice -> Purchase Receipt | S | 3 | `erp_stock` | FRM-04-002, ACC-05-026, STK-05-008 | 24 Des 2026 (sesi accounts): `7328cbd` \| ACC-06-002 transaksi antar company, 06-006 Purchase Receipt, 06-007 Stock Entry, 06-008 Delivery Note, 06-009 Mainte... |
| ACC-06-007 | dikerjakan | `make_stock_entry`: Purchase Invoice -> Stock Entry | S | 3 | `erp_stock` | FRM-04-002, ACC-05-026, STK-05-014 | 24 Des 2026 (sesi accounts): `7328cbd` \| ACC-06-002 transaksi antar company, 06-006 Purchase Receipt, 06-007 Stock Entry, 06-008 Delivery Note, 06-009 Mainte... |
| ACC-06-008 | dikerjakan | `make_delivery_note`: Sales Invoice -> Delivery Note | S | 3 | `erp_stock` | FRM-04-002, ACC-05-029, STK-05-001 | 24 Des 2026 (sesi accounts): `7328cbd` \| ACC-06-002 transaksi antar company, 06-006 Purchase Receipt, 06-007 Stock Entry, 06-008 Delivery Note, 06-009 Mainte... |
| ACC-06-009 | dikerjakan | `make_maintenance_schedule`: Sales Invoice -> Maintenance Schedule | S | 5 | `erp_maintenance` | FRM-04-002, ACC-05-029, MNT-05-001 | 24 Des 2026 (sesi accounts): `7328cbd` \| ACC-06-002 transaksi antar company, 06-006 Purchase Receipt, 06-007 Stock Entry, 06-008 Delivery Note, 06-009 Mainte... |

## ACC-07 Laporan

**Kriteria selesai:** Filter, kolom, dan total sama dengan laporan Python pada data uji yang sama.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| ACC-07-001 | dikerjakan | Laporan (Script Report): Account Balance | S | 3 | `erp_accounts` | FRM-08-001, ACC-02-007 | 23 Des 2026 (sesi accounts): `get_balance_on` per akun (akun grup menjumlahkan turunan, akun laba rugi sejak awal tahun buku). Belum golden test. |
| ACC-07-002 | dikerjakan | Laporan (Script Report): Accounts Payable | S | 3 | `erp_accounts` | FRM-08-001, ACC-05-026 | 23 Des 2026 (sesi accounts): Memakai inti yang sama dengan Accounts Receivable; golden test kini mencakup sisi Payable. Batasan sama dengan Receivable. |
| ACC-07-003 | dikerjakan | Laporan (Script Report): Accounts Payable Summary | S | 3 | `erp_accounts` | FRM-08-001, ACC-05-026 | 23 Des 2026 (sesi accounts): Sama, sisi Payable. Belum golden test dan belum ada tes skenario sendiri. |
| ACC-07-004 | dikerjakan | Laporan (Script Report): Accounts Receivable | XL | 3 | `erp_accounts` | FRM-08-001, ACC-05-029 | 23 Des 2026 (sesi accounts): Inti dari Payment Ledger Entry, retur dilipat ke faktur asal, umur per rentang, payment terms (dari Payment Schedule), group by ... |
| ACC-07-005 | dikerjakan | Laporan (Script Report): Accounts Receivable Summary | M | 3 | `erp_accounts` | FRM-08-001, ACC-05-029 | 23 Des 2026 (sesi accounts): Di atas laporan rinci: total per pihak, uang muka, saldo GL dan selisih, future payments, umur. Batasan sama dengan Accounts Rec... |
| ACC-07-006 | - | Laporan (Script Report): Asset Depreciation Ledger | M | 4 | `erp_assets` | FRM-08-001, AST-05-001 | 303 baris Python, 26 baris JS filter; DocType acuan: Asset |
| ACC-07-007 | - | Laporan (Script Report): Asset Depreciations and Balances | L | 4 | `erp_assets` | FRM-08-001, AST-05-001 | 901 baris Python, 23 baris JS filter; DocType acuan: Asset |
| ACC-07-008 | selesai | Laporan (Script Report): Balance Sheet | L | 3 | `erp_accounts` | FRM-08-001, ACC-05-010 | 23 Des 2026 (sesi accounts): Periode (Yearly/Half-Yearly/Quarterly/Monthly, Fiscal Year atau Date Range), saldo dari ACB PCV terakhir, provisional P/L, Total... |
| ACC-07-009 | dikerjakan | Laporan (Script Report): Bank Clearance Summary | M | 3 | `erp_accounts` | FRM-08-001, ACC-05-012 | 23 Des 2026 (sesi accounts): Port lengkap (Journal Entry, Payment Entry, Purchase Invoice tunai, pembayaran POS). Belum dibandingkan dengan Python (golden). |
| ACC-07-010 | selesai | Laporan (Script Report): Bank Reconciliation Statement | M | 3 | `erp_accounts` | FRM-08-001, ACC-05-012 | 23 Des 2026 (sesi accounts): Entri belum clearance dan saldo rekening koran. Tes: `tests/banking.rs`. |
| ACC-07-011 | dikerjakan | Laporan (Script Report): Billed Items To Be Received | M | 3 | `erp_accounts` | FRM-08-001, ACC-05-026 | 24 Des 2026 (sesi accounts): `1b6ee3f`, `eb83591` \| ACC-07-026/044 Delivered/Received Items To Be Billed, ACC-07-011 Billed Items To Be Received, ACC-07-033 ... |
| ACC-07-012 | dikerjakan | Laporan (Script Report): Budget Variance Report | M | 3 | `erp_accounts` | FRM-08-001, ACC-02-016 | 24 Des 2026 (sesi accounts): `c2a4041` \| ACC-07-037 POS Register, ACC-07-039 Payment Period Based On Invoice Date, ACC-07-032 Gross and Net Profit, ACC-07-04... |
| ACC-07-013 | - | Laporan (Script Report): Calculated Discount Mismatch | M | 3 | `erp_accounts` | FRM-08-001, ACC-05-029 | 194 baris Python, 13 baris JS filter; DocType acuan: Sales Invoice |
| ACC-07-014 | dikerjakan | Laporan (Script Report): Cash Flow | L | 3 | `erp_accounts` | FRM-08-001, ACC-05-010 | 24 Des 2026 (sesi accounts): `ea532d5`, `a66202b` \| ACC-07-014 Cash Flow (belum golden test) |
| ACC-07-015 | dikerjakan | Laporan (Script Report): Cheques and Deposits Incorrectly cleared | M | 3 | `erp_accounts` | FRM-08-001, ACC-05-017 | 24 Des 2026 (sesi accounts): `d742d40` \| ACC-07-049 Share Balance, ACC-07-050 Share Ledger, ACC-07-046 Sales Partners Commission, ACC-07-015 Cheques and Depo... |
| ACC-07-016 | dikerjakan | Laporan (Script Report): Consolidated Accounts Payable | S | 3 | `erp_accounts` | FRM-08-001, ACC-05-026 | 24 Des 2026 (sesi accounts): `c3ec7af` \| ACC-07-016 sampai 019 Consolidated AR/AP dan Summary |
| ACC-07-017 | dikerjakan | Laporan (Script Report): Consolidated Accounts Payable Summary | S | 3 | `erp_accounts` | FRM-08-001, ACC-05-026 | 24 Des 2026 (sesi accounts): `c3ec7af` \| ACC-07-016 sampai 019 Consolidated AR/AP dan Summary |
| ACC-07-018 | dikerjakan | Laporan (Script Report): Consolidated Accounts Receivable | M | 3 | `erp_accounts` | FRM-08-001, ACC-05-029 | 24 Des 2026 (sesi accounts): `c3ec7af` \| ACC-07-016 sampai 019 Consolidated AR/AP dan Summary |
| ACC-07-019 | dikerjakan | Laporan (Script Report): Consolidated Accounts Receivable Summary | S | 3 | `erp_accounts` | FRM-08-001, ACC-05-029 | 24 Des 2026 (sesi accounts): `c3ec7af` \| ACC-07-016 sampai 019 Consolidated AR/AP dan Summary |
| ACC-07-020 | - | Laporan (Script Report): Consolidated Financial Statement | L | 3 | `erp_accounts` | FRM-08-001, ACC-02-001 | 1080 baris Python, 177 baris JS filter; DocType acuan: Account |
| ACC-07-021 | dikerjakan | Laporan (Script Report): Consolidated Trial Balance | M | 3 | `erp_accounts` | FRM-08-001, ACC-05-010 | 24 Des 2026 (sesi accounts): Grup company, gabung per nama akun, Foreign Currency Translation Reserve. Belum: company beda mata uang dan presentation currenc... |
| ACC-07-022 | - | Laporan (Script Report): Custom Financial Statement | S | 3 | `erp_accounts` | FRM-08-001, ACC-05-010 | 12 baris Python, 35 baris JS filter; DocType acuan: GL Entry |
| ACC-07-023 | dikerjakan | Laporan (Script Report): Customer Ledger Summary | L | 3 | `erp_accounts` | FRM-08-001, ACC-05-029 | 24 Des 2026 (sesi accounts): `d271eaf` \| ACC-07-023 Customer Ledger Summary, ACC-07-051 Supplier Ledger Summary (belum golden test) |
| ACC-07-024 | dikerjakan | Laporan (Script Report): Day Book | M | 3 | `erp_accounts` | FRM-08-001, ACC-05-010 | 23 Des 2026 (sesi accounts): Port lengkap, termasuk baris anak `detailed`. Belum golden test. Tes: `tests/banking.rs`. |
| ACC-07-025 | - | Laporan (Script Report): Deferred Revenue and Expense | L | 3 | `erp_accounts` | FRM-08-001, ACC-05-010 | 513 baris Python, 121 baris JS filter; DocType acuan: GL Entry |
| ACC-07-026 | dikerjakan | Laporan (Script Report): Delivered Items To Be Billed | M | 3 | `erp_accounts` | FRM-08-001, ACC-05-029 | 24 Des 2026 (sesi accounts): `1b6ee3f`, `eb83591` \| ACC-07-026/044 Delivered/Received Items To Be Billed, ACC-07-011 Billed Items To Be Received, ACC-07-033 ... |
| ACC-07-027 | dikerjakan | Laporan (Script Report): Dimension-wise Accounts Balance Report | M | 3 | `erp_accounts` | FRM-08-001, ACC-05-010 | 24 Des 2026 (sesi accounts): `c2a4041` \| ACC-07-037 POS Register, ACC-07-039 Payment Period Based On Invoice Date, ACC-07-032 Gross and Net Profit, ACC-07-04... |
| ACC-07-028 | dikerjakan | Laporan (Script Report): Financial Ratios | M | 3 | `erp_accounts` | FRM-08-001, ACC-02-001 | 24 Des 2026 (sesi accounts): `e660b07` \| ACC-07-028 Financial Ratios (belum golden test) |
| ACC-07-029 | selesai | Laporan (Script Report): General Ledger | L | 3 | `erp_accounts` | FRM-08-001, ACC-05-010 | 23 Des 2026 (sesi accounts): Port `general_ledger.py`: pembuka/total/penutup per kelompok (akun, pihak, voucher, voucher digabung), saldo berjalan, filter ak... |
| ACC-07-030 | dikerjakan | Laporan (Script Report): General and Payment Ledger Comparison | M | 3 | `erp_accounts` | FRM-08-001, ACC-05-010 | 23 Des 2026 (sesi accounts): Port lengkap, termasuk pelipatan alokasi hasil rekonsiliasi dan pembatasan pihak. Belum golden test. |
| ACC-07-031 | - | Laporan (Script Report): Gross Profit | XL | 3 | `erp_accounts` | FRM-08-001, ACC-05-029 | 1584 baris Python, 121 baris JS filter; DocType acuan: Sales Invoice |
| ACC-07-032 | dikerjakan | Laporan (Script Report): Gross and Net Profit Report | M | 3 | `erp_accounts` | FRM-08-001, ACC-05-010 | 24 Des 2026 (sesi accounts): `c2a4041` \| ACC-07-037 POS Register, ACC-07-039 Payment Period Based On Invoice Date, ACC-07-032 Gross and Net Profit, ACC-07-04... |
| ACC-07-033 | dikerjakan | Laporan (Script Report): Inactive Sales Items | M | 3 | `erp_accounts` | FRM-08-001, ACC-05-029 | 24 Des 2026 (sesi accounts): `1b6ee3f`, `eb83591` \| ACC-07-026/044 Delivered/Received Items To Be Billed, ACC-07-011 Billed Items To Be Received, ACC-07-033 ... |
| ACC-07-034 | dikerjakan | Laporan (Script Report): Invalid Ledger Entries | M | 3 | `erp_accounts` | FRM-08-001, ACC-05-010 | 23 Des 2026 (sesi accounts): Port lengkap; voucher dari DocType yang tidak terdaftar dilewati (Python gagal). Belum golden test. |
| ACC-07-035 | dikerjakan | Laporan (Script Report): Item-wise Purchase Register | M | 3 | `erp_accounts` | FRM-08-001, ACC-05-026 | 24 Des 2026 (sesi accounts): `cc5dc8d` \| ACC-07-036/035 Item-wise Sales/Purchase Register (rincian pajak per item dihitung ulang; `Item Wise Tax Detail` tida... |
| ACC-07-036 | dikerjakan | Laporan (Script Report): Item-wise Sales Register | L | 3 | `erp_accounts` | FRM-08-001, ACC-05-029 | 24 Des 2026 (sesi accounts): `cc5dc8d` \| ACC-07-036/035 Item-wise Sales/Purchase Register (rincian pajak per item dihitung ulang; `Item Wise Tax Detail` tida... |
| ACC-07-037 | dikerjakan | Laporan (Script Report): POS Register | M | 3 | `erp_accounts` | FRM-08-001, ACC-05-014 | 24 Des 2026 (sesi accounts): `c2a4041` \| ACC-07-037 POS Register, ACC-07-039 Payment Period Based On Invoice Date, ACC-07-032 Gross and Net Profit, ACC-07-04... |
| ACC-07-038 | dikerjakan | Laporan (Script Report): Payment Ledger | M | 3 | `erp_accounts` | FRM-08-001, ACC-05-018 | 23 Des 2026 (sesi accounts): Port lengkap, termasuk pembatasan User Permission atas pihak. Belum golden test. |
| ACC-07-039 | dikerjakan | Laporan (Script Report): Payment Period Based On Invoice Date | M | 3 | `erp_accounts` | FRM-08-001, ACC-05-012 | 24 Des 2026 (sesi accounts): `c2a4041` \| ACC-07-037 POS Register, ACC-07-039 Payment Period Based On Invoice Date, ACC-07-032 Gross and Net Profit, ACC-07-04... |
| ACC-07-040 | selesai | Laporan (Script Report): Profit and Loss Statement | M | 3 | `erp_accounts` | FRM-08-001, ACC-05-010 | 23 Des 2026 (sesi accounts): Pendapatan/beban tahun berjalan, "Profit for the year" per periode. Batasan sama dengan Balance Sheet. Tes: `tests/reports.rs`. |
| ACC-07-041 | dikerjakan | Laporan (Script Report): Profitability Analysis | M | 3 | `erp_accounts` | FRM-08-001, ACC-05-010 | 24 Des 2026 (sesi accounts): `c2a4041` \| ACC-07-037 POS Register, ACC-07-039 Payment Period Based On Invoice Date, ACC-07-032 Gross and Net Profit, ACC-07-04... |
| ACC-07-042 | dikerjakan | Laporan (Script Report): Purchase Invoice Trends | S | 3 | `erp_accounts` | FRM-08-001, ACC-05-026 | 24 Des 2026 (sesi accounts): `14e4f2f`, `0f843ad` \| ACC-07-047 Sales Payment Summary, ACC-07-045/042 Sales/Purchase Invoice Trends |
| ACC-07-043 | dikerjakan | Laporan (Script Report): Purchase Register | L | 3 | `erp_accounts` | FRM-08-001, ACC-05-026 | 24 Des 2026 (sesi accounts): `be139d9` \| ACC-07-048 Sales Register, ACC-07-043 Purchase Register (belum `include_payments`, belum golden test) |
| ACC-07-044 | dikerjakan | Laporan (Script Report): Received Items To Be Billed | M | 3 | `erp_accounts` | FRM-08-001, ACC-05-026 | 24 Des 2026 (sesi accounts): `1b6ee3f`, `eb83591` \| ACC-07-026/044 Delivered/Received Items To Be Billed, ACC-07-011 Billed Items To Be Received, ACC-07-033 ... |
| ACC-07-045 | dikerjakan | Laporan (Script Report): Sales Invoice Trends | S | 3 | `erp_accounts` | FRM-08-001, ACC-05-029 | 24 Des 2026 (sesi accounts): `14e4f2f`, `0f843ad` \| ACC-07-047 Sales Payment Summary, ACC-07-045/042 Sales/Purchase Invoice Trends |
| ACC-07-046 | dikerjakan | Laporan (Script Report): Sales Partners Commission | S | 3 | `erp_accounts` | FRM-08-001, ACC-05-029 | 24 Des 2026 (sesi accounts): `d742d40` \| ACC-07-049 Share Balance, ACC-07-050 Share Ledger, ACC-07-046 Sales Partners Commission, ACC-07-015 Cheques and Depo... |
| ACC-07-047 | dikerjakan | Laporan (Script Report): Sales Payment Summary | L | 3 | `erp_accounts` | FRM-08-001, ACC-05-029 | 24 Des 2026 (sesi accounts): `14e4f2f`, `0f843ad` \| ACC-07-047 Sales Payment Summary, ACC-07-045/042 Sales/Purchase Invoice Trends |
| ACC-07-048 | dikerjakan | Laporan (Script Report): Sales Register | L | 3 | `erp_accounts` | FRM-08-001, ACC-05-029 | 24 Des 2026 (sesi accounts): `be139d9` \| ACC-07-048 Sales Register, ACC-07-043 Purchase Register (belum `include_payments`, belum golden test) |
| ACC-07-049 | dikerjakan | Laporan (Script Report): Share Balance | M | 3 | `erp_accounts` | FRM-08-001, ACC-05-030 | 24 Des 2026 (sesi accounts): `d742d40` \| ACC-07-049 Share Balance, ACC-07-050 Share Ledger, ACC-07-046 Sales Partners Commission, ACC-07-015 Cheques and Depo... |
| ACC-07-050 | dikerjakan | Laporan (Script Report): Share Ledger | S | 3 | `erp_accounts` | FRM-08-001, ACC-05-030 | 24 Des 2026 (sesi accounts): `d742d40` \| ACC-07-049 Share Balance, ACC-07-050 Share Ledger, ACC-07-046 Sales Partners Commission, ACC-07-015 Cheques and Depo... |
| ACC-07-051 | dikerjakan | Laporan (Script Report): Supplier Ledger Summary | S | 3 | `erp_accounts` | FRM-08-001, ACC-05-026 | 24 Des 2026 (sesi accounts): `d271eaf` \| ACC-07-023 Customer Ledger Summary, ACC-07-051 Supplier Ledger Summary (belum golden test) |
| ACC-07-052 | - | Laporan (Script Report): TDS Computation Summary | S | 3 | `erp_accounts` | FRM-08-001, ACC-05-026 | 95 baris Python, 61 baris JS filter; DocType acuan: Purchase Invoice |
| ACC-07-053 | - | Laporan (Script Report): Tax Withholding Details | M | 3 | `erp_accounts` | FRM-08-001, ACC-05-026 | 310 baris Python, 60 baris JS filter; DocType acuan: Purchase Invoice |
| ACC-07-054 | selesai | Laporan (Script Report): Trial Balance | L | 3 | `erp_accounts` | FRM-08-001, ACC-05-010 | 23 Des 2026 (sesi accounts): Saldo pembuka dari Account Closing Balance PCV terakhir (+GL sesudahnya) atau GL; `show_net_values`, akun grup, total, saringan ... |
| ACC-07-055 | dikerjakan | Laporan (Query Report): Trial Balance (Simple) | S | 3 | `erp_accounts` | FRM-08-001, ACC-05-010 | 23 Des 2026 (sesi accounts): Query Report diport sebagai Script Report. Belum golden test. |
| ACC-07-056 | dikerjakan | Laporan (Script Report): Trial Balance for Party | M | 3 | `erp_accounts` | FRM-08-001, ACC-05-010 | 23 Des 2026 (sesi accounts): Port lengkap kecuali pembatasan Company Restriction master. Belum golden test. |
| ACC-07-057 | dikerjakan | Laporan (Script Report): Voucher-wise Balance | S | 3 | `erp_accounts` | FRM-08-001, ACC-05-010 | 23 Des 2026 (sesi accounts): Port lengkap. Belum golden test. |

## ACC-08 Job terjadwal dan event

**Kriteria selesai:** Terdaftar di scheduler/event bus `frappe_core`; idempoten bila diulang; dicatat di log job.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| ACC-08-001 | dikerjakan | Job hourly_maintenance: `erpnext.accounts.doctype.bank_transaction_rule.bank_transaction_rule.scheduler_run_rule_evaluation` | S | 3 | `erp_accounts` | FRM-07-002 | 24 Des 2026 (sesi accounts): `2548d6c` \| ACC-05-023 Process Payment Reconciliation (sinkron saat dipicu), ACC-02-013 Bank Transaction Rule (regex ditolak), A... |
| ACC-08-002 | dikerjakan | Job daily_maintenance: `erpnext.accounts.doctype.fiscal_year.fiscal_year.auto_create_fiscal_year` | S | 3 | `erp_accounts` | FRM-07-002 | 24 Des 2026 (sesi accounts): `f293b67` \| ACC-08-002 tahun buku otomatis; ACC-08-004/007/009 revaluasi kurs otomatis |
| ACC-08-003 | - | Job daily_maintenance: `erpnext.accounts.doctype.process_statement_of_accounts.process_statement_of_accounts.send_auto_email` | S | 3 | `erp_accounts` | FRM-07-002 | - |
| ACC-08-004 | dikerjakan | Job daily_maintenance: `erpnext.accounts.utils.auto_create_exchange_rate_revaluation_daily` | S | 3 | `erp_accounts` | FRM-07-002 | 24 Des 2026 (sesi accounts): `f293b67` \| ACC-08-002 tahun buku otomatis; ACC-08-004/007/009 revaluasi kurs otomatis |
| ACC-08-005 | - | Job daily_maintenance: `erpnext.accounts.utils.run_ledger_health_checks` | S | 3 | `erp_accounts` | FRM-07-002 | - |
| ACC-08-006 | dikerjakan | Job daily_maintenance: `erpnext.accounts.doctype.process_subscription.process_subscription.create_subscription_process` | S | 3 | `erp_accounts` | FRM-07-002 | 24 Des 2026 (sesi accounts): `0b40af8` \| Subscription (periode, status, invoice, batal/mulai ulang), ACC-05-025 Process Subscription, ACC-08-006 job `create_... |
| ACC-08-007 | dikerjakan | Job weekly: `erpnext.accounts.utils.auto_create_exchange_rate_revaluation_weekly` | S | 3 | `erp_accounts` | FRM-07-002 | 24 Des 2026 (sesi accounts): `f293b67` \| ACC-08-002 tahun buku otomatis; ACC-08-004/007/009 revaluasi kurs otomatis |
| ACC-08-008 | dikerjakan | Job monthly_long: `erpnext.accounts.deferred_revenue.process_deferred_accounting` | S | 3 | `erp_accounts` | FRM-07-002 | 24 Des 2026 (sesi accounts): `9ee1801`, `7666bb3` \| Deferred revenue/expense: ACC-05-022, ACC-04-007, ACC-04-045, ACC-08-008 (tanpa savepoint per posting dan... |
| ACC-08-009 | dikerjakan | Job monthly_long: `erpnext.accounts.utils.auto_create_exchange_rate_revaluation_monthly` | S | 3 | `erp_accounts` | FRM-07-002 | 24 Des 2026 (sesi accounts): `f293b67` \| ACC-08-002 tahun buku otomatis; ACC-08-004/007/009 revaluasi kurs otomatis |
| ACC-08-010 | dikerjakan | Event `tuple(period_closing_doctypes)`.validate -> `erpnext.accounts.doctype.accounting_period.accounting_period.validate_accounting_period_on_doc_save` | S | 3 | `erp_accounts` | FRM-04-005 | 23 Des 2026 (sesi accounts): `validate_accounting_period_on_doc_save` dipanggil dari `validate` Sales/Purchase Invoice, Journal Entry, Payment Entry, Dunning... |
| ACC-08-011 | - | Event `Integration Request`.validate -> `erpnext.accounts.doctype.payment_request.payment_request.validate_payment` | S | 3 | `erp_accounts` | FRM-04-005 | - |

## ACC-09 Endpoint API

**Kriteria selesai:** Kontrak request/response terdokumentasi; permission dicek; tes API lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| ACC-09-001 | dikerjakan | Endpoint API di `accounts/bulk_payment.py` (2) | S | 3 | `erp_accounts` | FRM-06-002 | 24 Des 2026 (sesi accounts): `eeff3b0`, `d1c0ae9` \| Endpoint: merge akun, ACC-09-032 Ledger Merge (sinkron), ACC-09-020, 046, 045, 024, 009, 061, 001; sebagi... |
| ACC-09-002 | dikerjakan | Endpoint API di `accounts/custom/address.py` (2) | S | 3 | `erp_accounts` | FRM-06-002 | 24 Des 2026 (sesi accounts): Endpoint POS dan form \| `update_payments`, `set_missing_values`, `make_merge_log` (bagian ACC-09-044), Sales Invoice `set_missin... |
| ACC-09-003 | selesai | Endpoint API di `accounts/dashboard_chart_source/account_balance_timeline/account_balance_timeline.py` (1) | S | 3 | `erp_accounts` | FRM-06-002 | 24 Des 2026 (sesi accounts): Endpoint kecil \| Account Balance Timeline (ACC-04-040, ACC-09-003), `get_billing_heatmap`, `calculate_difference_on_allocation_c... |
| ACC-09-004 | - | Endpoint API di `accounts/default_accounts.py` (2) | S | 3 | `erp_accounts` | FRM-06-002 | get_company_default_account, get_purpose_options |
| ACC-09-005 | dikerjakan | Endpoint API di `accounts/doctype/account/account.py` (6) | S | 1 | `erp_accounts_core` | FRM-06-002 | 24 Des 2026 (sesi accounts): `078c8e3` \| Endpoint: ACC-09-005 `account.py` (konversi, nomor akun, root company, parent; merge belum), ACC-09-023 `cost_center... |
| ACC-09-006 | dikerjakan | Endpoint API di `accounts/doctype/account/chart_of_accounts/chart_of_accounts.py` (4) | S | 1 | `erp_accounts_core` | FRM-06-002 | 24 Des 2026 (sesi accounts): Bagan akun dan dimensi \| `get_chart`, `get_charts_for_country`, `build_tree_from_json`, `validate_bank_account` (ACC-09-006, han... |
| ACC-09-007 | selesai | Endpoint API di `accounts/doctype/accounting_dimension/accounting_dimension.py` (2) | S | 1 | `erp_accounts_core` | FRM-06-002 | 24 Des 2026 (sesi accounts): Bagan akun dan dimensi \| `get_chart`, `get_charts_for_country`, `build_tree_from_json`, `validate_bank_account` (ACC-09-006, han... |
| ACC-09-008 | selesai | Endpoint API di `accounts/doctype/accounting_period/accounting_period.py` (1) | S | 1 | `erp_accounts_core` | FRM-06-002 | 23 Des 2026 (sesi accounts): `get_doctypes_for_closing`. |
| ACC-09-009 | dikerjakan | Endpoint API di `accounts/doctype/accounts_settings/accounts_settings.py` (1) | S | 1 | `erp_accounts_core` | FRM-06-002 | 24 Des 2026 (sesi accounts): `eeff3b0`, `d1c0ae9` \| Endpoint: merge akun, ACC-09-032 Ledger Merge (sinkron), ACC-09-020, 046, 045, 024, 009, 061, 001; sebagi... |
| ACC-09-010 | selesai | Endpoint API di `accounts/doctype/bank_account/bank_account.py` (4) | S | 1 | `erp_accounts_core` | FRM-06-002 | 23 Des 2026 (sesi accounts): Keempat endpoint, ada di `erp_accounts` (bukan `erp_accounts_core`); `get_list` belum disaring User Permission per baris. |
| ACC-09-011 | selesai | Endpoint API di `accounts/doctype/bank_clearance/bank_clearance.py` (2) | S | 3 | `erp_accounts` | FRM-06-002 | 23 Des 2026 (sesi accounts): 2 dari 2, dengan cek permission. |
| ACC-09-012 | selesai | Endpoint API di `accounts/doctype/bank_guarantee/bank_guarantee.py` (1) | S | 3 | `erp_accounts` | FRM-06-002 | 24 Des 2026 (sesi accounts): `0b40af8`, `8af3e19` \| ACC-09-059 `subscription.py` (4 dari 6; heatmap dan plan dimensions belum), ACC-09-012 `bank_guarantee.py` |
| ACC-09-013 | selesai | Endpoint API di `accounts/doctype/bank_reconciliation_tool/bank_reconciliation_tool.py` (19) | M | 3 | `erp_accounts` | FRM-06-002 | 23 Des 2026 (sesi accounts): 19 dari 19 dengan cek permission. |
| ACC-09-014 | - | Endpoint API di `accounts/doctype/bank_statement_import/bank_statement_import.py` (8) | M | 1 | `erp_accounts_core` | FRM-06-002 | convert_mt940_to_csv, download_errored_template, download_import_log, form_start_import, get_import_logs, get_import_status, get_preview_from_template, uploa... |
| ACC-09-015 | - | Endpoint API di `accounts/doctype/bank_statement_import_log/bank_statement_import_log.py` (7) | M | 1 | `erp_accounts_core` | FRM-06-002 | get_statement_details, insert_transactions, reextract_pdf_table, set_header_index, set_pdf_table_header, update_column_mapping, update_pdf_tables |
| ACC-09-016 | selesai | Endpoint API di `accounts/doctype/bank_transaction/bank_transaction.py` (4) | S | 3 | `erp_accounts` | FRM-06-002 | 23 Des 2026 (sesi accounts): 4 dari 4, termasuk `remove_payment_entries` (metode dokumen didaftarkan sebagai metode biasa). |
| ACC-09-017 | - | Endpoint API di `accounts/doctype/bank_transaction/bank_transaction_upload.py` (2) | S | 3 | `erp_accounts` | FRM-06-002 | create_bank_entries, upload_bank_statement |
| ACC-09-018 | - | Endpoint API di `accounts/doctype/bank_transaction_rule/bank_transaction_rule.py` (1) | S | 1 | `erp_accounts_core` | FRM-06-002 | run_rule_evaluation |
| ACC-09-019 | - | Endpoint API di `accounts/doctype/bisect_accounting_statements/bisect_accounting_statements.py` (4) | S | 3 | `erp_accounts` | FRM-06-002 | bisect_left, bisect_right, build_tree, move_up |
| ACC-09-020 | dikerjakan | Endpoint API di `accounts/doctype/budget/budget.py` (1) | S | 3 | `erp_accounts` | FRM-06-002 | 24 Des 2026 (sesi accounts): `eeff3b0`, `d1c0ae9` \| Endpoint: merge akun, ACC-09-032 Ledger Merge (sinkron), ACC-09-020, 046, 045, 024, 009, 061, 001; sebagi... |
| ACC-09-021 | - | Endpoint API di `accounts/doctype/chart_of_accounts_importer/chart_of_accounts_importer.py` (4) | S | 3 | `erp_accounts` | FRM-06-002 | download_template, get_coa, import_coa, validate_company |
| ACC-09-022 | - | Endpoint API di `accounts/doctype/cheque_print_template/cheque_print_template.py` (1) | S | 1 | `erp_accounts_core` | FRM-06-002 | create_or_update_cheque_print_format |
| ACC-09-023 | dikerjakan | Endpoint API di `accounts/doctype/cost_center/cost_center.py` (2) | S | 1 | `erp_accounts_core` | FRM-06-002 | 24 Des 2026 (sesi accounts): `078c8e3` \| Endpoint: ACC-09-005 `account.py` (konversi, nomor akun, root company, parent; merge belum), ACC-09-023 `cost_center... |
| ACC-09-024 | dikerjakan | Endpoint API di `accounts/doctype/currency_exchange_settings/currency_exchange_settings.py` (1) | S | 3 | `erp_accounts` | FRM-06-002 | 24 Des 2026 (sesi accounts): `eeff3b0`, `d1c0ae9` \| Endpoint: merge akun, ACC-09-032 Ledger Merge (sinkron), ACC-09-020, 046, 045, 024, 009, 061, 001; sebagi... |
| ACC-09-025 | selesai | Endpoint API di `accounts/doctype/dunning/dunning.py` (1) | S | 3 | `erp_accounts` | FRM-06-002 | 23 Des 2026 (sesi accounts): `get_dunning_letter_text` diekspos dengan cek permission; bahasa diisi dan body/closing dikosongkan bila teks tidak ada. Render ... |
| ACC-09-026 | selesai | Endpoint API di `accounts/doctype/exchange_rate_revaluation/exchange_rate_revaluation.py` (5) | S | 3 | `erp_accounts` | FRM-06-002 | 23 Des 2026 (sesi accounts): 5 dari 5 dengan cek permission. Tes: `tests/revaluation.rs`. |
| ACC-09-027 | - | Endpoint API di `accounts/doctype/financial_report_template/financial_report_engine.py` (2) | S | 1 | `erp_accounts_core` | FRM-06-002 | get_children_accounts, get_filtered_accounts |
| ACC-09-028 | selesai | Endpoint API di `accounts/doctype/invoice_discounting/invoice_discounting.py` (3) | S | 3 | `erp_accounts` | FRM-06-002 | 24 Des 2026 (sesi accounts): `24d4af9` \| ACC-05-011 (GL, status Sanctioned/Disbursed/Settled dari Journal Entry, akun piutang diskonto) dan ACC-09-028 endpoi... |
| ACC-09-029 | dikerjakan | Endpoint API di `accounts/doctype/journal_entry/journal_entry.py` (9) | M | 3 | `erp_accounts` | FRM-06-002 | 24 Des 2026 (sesi accounts): `75beae0` \| ACC-09-029 `journal_entry.py` (8 dari 9; `get_balance_for_periodic_accounting` ditolak), ACC-09-030 mapper (3 dari 4... |
| ACC-09-030 | dikerjakan | Endpoint API di `accounts/doctype/journal_entry/mapper.py` (4) | S | 3 | `erp_accounts` | FRM-06-002 | 24 Des 2026 (sesi accounts): `75beae0` \| ACC-09-029 `journal_entry.py` (8 dari 9; `get_balance_for_periodic_accounting` ditolak), ACC-09-030 mapper (3 dari 4... |
| ACC-09-031 | dikerjakan | Endpoint API di `accounts/doctype/journal_entry_template/journal_entry_template.py` (1) | S | 1 | `erp_accounts_core` | FRM-06-002 | 24 Des 2026 (sesi accounts): `078c8e3` \| Endpoint: ACC-09-005 `account.py` (konversi, nomor akun, root company, parent; merge belum), ACC-09-023 `cost_center... |
| ACC-09-032 | dikerjakan | Endpoint API di `accounts/doctype/ledger_merge/ledger_merge.py` (1) | S | 1 | `erp_accounts_core` | FRM-06-002 | 24 Des 2026 (sesi accounts): `eeff3b0`, `d1c0ae9` \| Endpoint: merge akun, ACC-09-032 Ledger Merge (sinkron), ACC-09-020, 046, 045, 024, 009, 061, 001; sebagi... |
| ACC-09-033 | selesai | Endpoint API di `accounts/doctype/loyalty_program/loyalty_program.py` (3) | S | 1 | `erp_accounts_core` | FRM-06-002 | 24 Des 2026 (sesi accounts): `860782f` \| Loyalty lewat Sales Invoice (perolehan, penukaran, GL, tier); ACC-09-033 endpoint `loyalty_program.py`, ACC-09-057 `... |
| ACC-09-034 | dikerjakan | Endpoint API di `accounts/doctype/monthly_distribution/monthly_distribution.py` (1) | S | 1 | `erp_accounts_core` | FRM-06-002 | 24 Des 2026 (sesi accounts): `078c8e3` \| Endpoint: ACC-09-005 `account.py` (konversi, nomor akun, root company, parent; merge belum), ACC-09-023 `cost_center... |
| ACC-09-035 | - | Endpoint API di `accounts/doctype/opening_invoice_creation_tool/opening_invoice_creation_tool.py` (2) | S | 3 | `erp_accounts` | FRM-06-002 | get_temporary_opening_account, make_invoices |
| ACC-09-036 | dikerjakan | Endpoint API di `accounts/doctype/party_link/party_link.py` (1) | S | 1 | `erp_accounts_core` | FRM-06-002 | 24 Des 2026 (sesi accounts): `078c8e3` \| Endpoint: ACC-09-005 `account.py` (konversi, nomor akun, root company, parent; merge belum), ACC-09-023 `cost_center... |
| ACC-09-037 | dikerjakan | Endpoint API di `accounts/doctype/payment_entry/payment_entry.py` (10) | M | 3 | `erp_accounts` | FRM-06-002 | 24 Des 2026 (sesi accounts): Form Payment Entry \| `get_outstanding_reference_documents`, `get_reference_details`, `get_party_details`, `get_party_balance`, `... |
| ACC-09-038 | dikerjakan | Endpoint API di `accounts/doctype/payment_entry/record_payment.py` (3) | S | 3 | `erp_accounts` | FRM-06-002 | 24 Des 2026 (sesi accounts): Record Payment \| ACC-04-020 dan ACC-09-038 (satu mata uang, tanpa diskon dan surel) |
| ACC-09-039 | - | Endpoint API di `accounts/doctype/payment_order/payment_order.py` (3) | S | 3 | `erp_accounts` | FRM-06-002 | get_mop_query, get_supplier_query, make_payment_records |
| ACC-09-040 | selesai | Endpoint API di `accounts/doctype/payment_reconciliation/payment_reconciliation.py` (6) | S | 3 | `erp_accounts` | FRM-06-002 | 24 Des 2026 (sesi accounts): 6 dari 6. |
| ACC-09-041 | dikerjakan | Endpoint API di `accounts/doctype/payment_request/payment_request.py` (10) | M | 3 | `erp_accounts` | FRM-06-002 | 24 Des 2026 (sesi accounts): Endpoint form lain \| Sales Invoice (mode pembayaran, loyalitas, antar company, diskonto), `get_fiscal_year_filter_field`, `get_a... |
| ACC-09-042 | - | Endpoint API di `accounts/doctype/period_closing_voucher/period_closing_voucher.py` (2) | S | 3 | `erp_accounts` | FRM-06-002 | get_period_start_end_date, get_stock_value_difference |
| ACC-09-043 | dikerjakan | Endpoint API di `accounts/doctype/pos_closing_entry/pos_closing_entry.py` (3) | S | 3 | `erp_accounts` | FRM-06-002 | 24 Des 2026 (sesi accounts): `e7a1a33` \| ACC-05-016 POS Opening Entry, ACC-05-013 POS Closing Entry (mode Sales Invoice); `get_invoices`, `get_cashiers` (bag... |
| ACC-09-044 | dikerjakan | Endpoint API di `accounts/doctype/pos_invoice/pos_invoice.py` (8) | M | 3 | `erp_accounts` | FRM-06-002 | 24 Des 2026 (sesi accounts): Endpoint POS dan form \| `update_payments`, `set_missing_values`, `make_merge_log` (bagian ACC-09-044), Sales Invoice `set_missin... |
| ACC-09-045 | dikerjakan | Endpoint API di `accounts/doctype/pos_profile/pos_profile.py` (1) | S | 1 | `erp_accounts_core` | FRM-06-002 | 24 Des 2026 (sesi accounts): `eeff3b0`, `d1c0ae9` \| Endpoint: merge akun, ACC-09-032 Ledger Merge (sinkron), ACC-09-020, 046, 045, 024, 009, 061, 001; sebagi... |
| ACC-09-046 | dikerjakan | Endpoint API di `accounts/doctype/pos_settings/pos_settings.py` (1) | S | 3 | `erp_accounts` | FRM-06-002 | 24 Des 2026 (sesi accounts): `eeff3b0`, `d1c0ae9` \| Endpoint: merge akun, ACC-09-032 Ledger Merge (sinkron), ACC-09-020, 046, 045, 024, 009, 061, 001; sebagi... |
| ACC-09-047 | selesai | Endpoint API di `accounts/doctype/pricing_rule/pricing_rule.py` (4) | S | 1 | `erp_accounts_core` | FRM-06-002 | 24 Des 2026 (sesi accounts): Pricing Rule \| `apply_pricing_rule`, `remove_pricing_rule_for_item`, `remove_pricing_rules`, `get_item_uoms`; ACC-09-047 |
| ACC-09-048 | - | Endpoint API di `accounts/doctype/process_payment_reconciliation/process_payment_reconciliation.py` (4) | S | 3 | `erp_accounts` | FRM-06-002 | get_reconciled_count, is_any_doc_running, pause_job_for_doc, trigger_job_for_doc |
| ACC-09-049 | - | Endpoint API di `accounts/doctype/process_period_closing_voucher/process_period_closing_voucher.py` (5) | S | 3 | `erp_accounts` | FRM-06-002 | cancel_pcv_processing, pause_pcv_processing, resume_pcv_processing, schedule_next_date, start_pcv_processing |
| ACC-09-050 | selesai | Endpoint API di `accounts/doctype/process_statement_of_accounts/process_statement_of_accounts.py` (5) | S | 1 | `erp_accounts_core` | FRM-06-002 | 24 Des 2026 (sesi accounts): Endpoint kecil \| Account Balance Timeline (ACC-04-040, ACC-09-003), `get_billing_heatmap`, `calculate_difference_on_allocation_c... |
| ACC-09-051 | - | Endpoint API di `accounts/doctype/purchase_invoice/mapper.py` (2) | S | 3 | `erp_accounts` | FRM-06-002 | make_debit_note, make_inter_company_sales_invoice |
| ACC-09-052 | dikerjakan | Endpoint API di `accounts/doctype/purchase_invoice/purchase_invoice.py` (3) | S | 3 | `erp_accounts` | FRM-06-002 | 24 Des 2026 (sesi accounts): `078c8e3` \| Endpoint: ACC-09-005 `account.py` (konversi, nomor akun, root company, parent; merge belum), ACC-09-023 `cost_center... |
| ACC-09-053 | dikerjakan | Endpoint API di `accounts/doctype/repost_accounting_ledger/repost_accounting_ledger.py` (3) | S | 3 | `erp_accounts` | FRM-06-002 | 24 Des 2026 (sesi accounts): `272a994`…`4213564` \| ACC-05-031 Unreconcile Payment + ACC-09-062; ACC-05-028 Repost Payment Ledger + ACC-09-054; ACC-05-027 Rep... |
| ACC-09-054 | selesai | Endpoint API di `accounts/doctype/repost_payment_ledger/repost_payment_ledger.py` (2) | S | 3 | `erp_accounts` | FRM-06-002 | 24 Des 2026 (sesi accounts): `272a994`…`4213564` \| ACC-05-031 Unreconcile Payment + ACC-09-062; ACC-05-028 Repost Payment Ledger + ACC-09-054; ACC-05-027 Rep... |
| ACC-09-055 | dikerjakan | Endpoint API di `accounts/doctype/sales_invoice/mapper.py` (4) | S | 3 | `erp_accounts` | FRM-06-002 | 24 Des 2026 (sesi accounts): Endpoint form lain \| Sales Invoice (mode pembayaran, loyalitas, antar company, diskonto), `get_fiscal_year_filter_field`, `get_a... |
| ACC-09-056 | dikerjakan | Endpoint API di `accounts/doctype/sales_invoice/sales_invoice.py` (8) | M | 3 | `erp_accounts` | FRM-06-002 | 24 Des 2026 (sesi accounts): Endpoint POS dan form \| `update_payments`, `set_missing_values`, `make_merge_log` (bagian ACC-09-044), Sales Invoice `set_missin... |
| ACC-09-057 | selesai | Endpoint API di `accounts/doctype/sales_invoice/services/loyalty.py` (1) | S | 3 | `erp_accounts` | FRM-06-002 | 24 Des 2026 (sesi accounts): `860782f` \| Loyalty lewat Sales Invoice (perolehan, penukaran, GL, tier); ACC-09-033 endpoint `loyalty_program.py`, ACC-09-057 `... |
| ACC-09-058 | dikerjakan | Endpoint API di `accounts/doctype/share_transfer/share_transfer.py` (1) | S | 3 | `erp_accounts` | FRM-06-002 | 24 Des 2026 (sesi accounts): `078c8e3` \| Endpoint: ACC-09-005 `account.py` (konversi, nomor akun, root company, parent; merge belum), ACC-09-023 `cost_center... |
| ACC-09-059 | dikerjakan | Endpoint API di `accounts/doctype/subscription/subscription.py` (6) | S | 1 | `erp_accounts_core` | FRM-06-002 | 24 Des 2026 (sesi accounts): Endpoint form lain \| Sales Invoice (mode pembayaran, loyalitas, antar company, diskonto), `get_fiscal_year_filter_field`, `get_a... |
| ACC-09-060 | dikerjakan | Endpoint API di `accounts/doctype/subscription_plan/subscription_plan.py` (1) | S | 1 | `erp_accounts_core` | FRM-06-002 | 24 Des 2026 (sesi accounts): `078c8e3` \| Endpoint: ACC-09-005 `account.py` (konversi, nomor akun, root company, parent; merge belum), ACC-09-023 `cost_center... |
| ACC-09-061 | selesai | Endpoint API di `accounts/doctype/tax_rule/tax_rule.py` (1) | S | 1 | `erp_accounts_core` | FRM-06-002 | 24 Des 2026 (sesi accounts): `eeff3b0`, `d1c0ae9` \| Endpoint: merge akun, ACC-09-032 Ledger Merge (sinkron), ACC-09-020, 046, 045, 024, 009, 061, 001; sebagi... |
| ACC-09-062 | dikerjakan | Endpoint API di `accounts/doctype/unreconcile_payment/unreconcile_payment.py` (4) | S | 3 | `erp_accounts` | FRM-06-002 | 24 Des 2026 (sesi accounts): `272a994`…`4213564` \| ACC-05-031 Unreconcile Payment + ACC-09-062; ACC-05-028 Repost Payment Ledger + ACC-09-054; ACC-05-027 Rep... |
| ACC-09-063 | - | Endpoint API di `accounts/party.py` (6) | S | 2 | `erp_party` | FRM-06-002 | get_address_tax_category, get_due_date, get_party_account, get_party_details, get_payment_terms_template, set_taxes |
| ACC-09-064 | - | Endpoint API di `accounts/services/child_item_update.py` (1) | S | 3 | `erp_accounts` | FRM-06-002 | update_child_qty_rate |
| ACC-09-065 | dikerjakan | Endpoint API di `accounts/services/payment_schedule.py` (2) | S | 3 | `erp_accounts` | FRM-06-002 | 24 Des 2026 (sesi accounts): `078c8e3` \| Endpoint: ACC-09-005 `account.py` (konversi, nomor akun, root company, parent; merge belum), ACC-09-023 `cost_center... |
| ACC-09-066 | selesai | Endpoint API di `accounts/services/taxes.py` (3) | S | 3 | `erp_accounts` | FRM-06-002 | 24 Des 2026 (sesi accounts): `078c8e3` \| Endpoint: ACC-09-005 `account.py` (konversi, nomor akun, root company, parent; merge belum), ACC-09-023 `cost_center... |
| ACC-09-067 | dikerjakan | Endpoint API di `accounts/utils.py` (11) | M | 1 | `erp_accounts_core` | FRM-06-002 | 24 Des 2026 (sesi accounts): Bagan akun dan dimensi \| `get_chart`, `get_charts_for_country`, `build_tree_from_json`, `validate_bank_account` (ACC-09-006, han... |

## ACC-10 UI (bergantung keputusan frontend)

**Kriteria selesai:** Form/list berfungsi setara dengan JS lama sesuai keputusan frontend.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| ACC-10-001 | - | UI form/list: Account | L | 1 | `erp_accounts_core` | FRM-01-003 | 655 baris JS |
| ACC-10-002 | - | UI form/list: Account Category | S | 1 | `erp_accounts_core` | FRM-01-003 | 8 baris JS |
| ACC-10-003 | - | UI form/list: Account Closing Balance | S | 1 | `erp_accounts_core` | FRM-01-003 | 8 baris JS |
| ACC-10-004 | - | UI form/list: Accounting Dimension | S | 1 | `erp_accounts_core` | FRM-01-003 | 91 baris JS |
| ACC-10-005 | - | UI form/list: Accounting Dimension Filter | S | 1 | `erp_accounts_core` | FRM-01-003 | 85 baris JS |
| ACC-10-006 | - | UI form/list: Accounting Period | S | 1 | `erp_accounts_core` | FRM-01-003 | 34 baris JS |
| ACC-10-007 | - | UI form/list: Accounts Settings | S | 1 | `erp_accounts_core` | FRM-01-003 | 67 baris JS |
| ACC-10-008 | - | UI form/list: Advance Payment Ledger Entry | S | 1 | `erp_accounts_core` | FRM-01-003 | 10 baris JS |
| ACC-10-009 | - | UI form/list: Bank | S | 1 | `erp_accounts_core` | FRM-01-003 | 132 baris JS |
| ACC-10-010 | - | UI form/list: Bank Account | S | 1 | `erp_accounts_core` | FRM-01-003 | 45 baris JS |
| ACC-10-011 | - | UI form/list: Bank Account Balance | S | 1 | `erp_accounts_core` | FRM-01-003 | 8 baris JS |
| ACC-10-012 | - | UI form/list: Bank Account Subtype | S | 1 | `erp_accounts_core` | FRM-01-003 | 6 baris JS |
| ACC-10-013 | - | UI form/list: Bank Account Type | S | 1 | `erp_accounts_core` | FRM-01-003 | 7 baris JS |
| ACC-10-014 | - | UI form/list: Bank Clearance | S | 3 | `erp_accounts` | FRM-01-003 | 69 baris JS |
| ACC-10-015 | - | UI form/list: Bank Guarantee | S | 3 | `erp_accounts` | FRM-01-003 | 78 baris JS |
| ACC-10-016 | - | UI form/list: Bank Reconciliation Tool | M | 3 | `erp_accounts` | FRM-01-003 | 207 baris JS |
| ACC-10-017 | - | UI form/list: Bank Statement Import | L | 1 | `erp_accounts_core` | FRM-01-003 | 633 baris JS |
| ACC-10-018 | - | UI form/list: Bank Statement Import Log | S | 1 | `erp_accounts_core` | FRM-01-003 | 12 baris JS |
| ACC-10-019 | - | UI form/list: Bank Transaction | S | 3 | `erp_accounts` | FRM-01-003 | 79 baris JS |
| ACC-10-020 | - | UI form/list: Bank Transaction Rule | S | 1 | `erp_accounts_core` | FRM-01-003 | 20 baris JS |
| ACC-10-021 | - | UI form/list: Bisect Accounting Statements | S | 3 | `erp_accounts` | FRM-01-003 | 97 baris JS |
| ACC-10-022 | - | UI form/list: Bisect Nodes | S | 1 | `erp_accounts_core` | FRM-01-003 | 8 baris JS |
| ACC-10-023 | - | UI form/list: Budget | S | 3 | `erp_accounts` | FRM-01-003 | 147 baris JS |
| ACC-10-024 | - | UI form/list: Cashier Closing | S | 3 | `erp_accounts` | FRM-01-003 | 10 baris JS |
| ACC-10-025 | - | UI form/list: Chart of Accounts Importer | M | 3 | `erp_accounts` | FRM-01-003 | 248 baris JS |
| ACC-10-026 | - | UI form/list: Cheque Print Template | S | 1 | `erp_accounts_core` | FRM-01-003 | 99 baris JS |
| ACC-10-027 | - | UI form/list: Cost Center | M | 1 | `erp_accounts_core` | FRM-01-003 | 288 baris JS |
| ACC-10-028 | - | UI form/list: Cost Center Allocation | S | 3 | `erp_accounts` | FRM-01-003 | 24 baris JS |
| ACC-10-029 | - | UI form/list: Coupon Code | S | 1 | `erp_accounts_core` | FRM-01-003 | 22 baris JS |
| ACC-10-030 | - | UI form/list: Currency Exchange Settings | S | 3 | `erp_accounts` | FRM-01-003 | 64 baris JS |
| ACC-10-031 | - | UI form/list: Dunning | M | 3 | `erp_accounts` | FRM-01-003 | 299 baris JS |
| ACC-10-032 | - | UI form/list: Dunning Type | S | 1 | `erp_accounts_core` | FRM-01-003 | 24 baris JS |
| ACC-10-033 | - | UI form/list: Exchange Rate Revaluation | M | 3 | `erp_accounts` | FRM-01-003 | 178 baris JS |
| ACC-10-034 | - | UI form/list: Finance Book | S | 1 | `erp_accounts_core` | FRM-01-003 | 6 baris JS |
| ACC-10-035 | - | UI form/list: Financial Report Template | M | 1 | `erp_accounts_core` | FRM-01-003 | 440 baris JS |
| ACC-10-036 | - | UI form/list: Fiscal Year | S | 1 | `erp_accounts_core` | FRM-01-003 | 19 baris JS |
| ACC-10-037 | - | UI form/list: GL Entry | S | 1 | `erp_accounts_core` | FRM-01-003 | 8 baris JS |
| ACC-10-038 | - | UI form/list: Invoice Discounting | M | 3 | `erp_accounts` | FRM-01-003 | 249 baris JS |
| ACC-10-039 | - | UI form/list: Item Tax Template | S | 1 | `erp_accounts_core` | FRM-01-003 | 58 baris JS |
| ACC-10-040 | - | UI form/list: Journal Entry | L | 3 | `erp_accounts` | FRM-01-003 | 751 baris JS |
| ACC-10-041 | - | UI form/list: Journal Entry Template | S | 1 | `erp_accounts_core` | FRM-01-003 | 112 baris JS |
| ACC-10-042 | - | UI form/list: Ledger Health | S | 1 | `erp_accounts_core` | FRM-01-003 | 8 baris JS |
| ACC-10-043 | - | UI form/list: Ledger Health Monitor | S | 3 | `erp_accounts` | FRM-01-003 | 8 baris JS |
| ACC-10-044 | - | UI form/list: Ledger Merge | S | 1 | `erp_accounts_core` | FRM-01-003 | 130 baris JS |
| ACC-10-045 | - | UI form/list: Loyalty Point Entry | S | 1 | `erp_accounts_core` | FRM-01-003 | 6 baris JS |
| ACC-10-046 | - | UI form/list: Loyalty Program | S | 1 | `erp_accounts_core` | FRM-01-003 | 73 baris JS |
| ACC-10-047 | - | UI form/list: Mode of Payment | S | 1 | `erp_accounts_core` | FRM-01-003 | 18 baris JS |
| ACC-10-048 | - | UI form/list: Monthly Distribution | S | 1 | `erp_accounts_core` | FRM-01-003 | 16 baris JS |
| ACC-10-049 | - | UI form/list: Opening Invoice Creation Tool | M | 3 | `erp_accounts` | FRM-01-003 | 255 baris JS |
| ACC-10-050 | - | UI form/list: POS Closing Entry | M | 3 | `erp_accounts` | FRM-01-003 | 219 baris JS |
| ACC-10-051 | - | UI form/list: POS Invoice | M | 3 | `erp_accounts` | FRM-01-003 | 559 baris JS |
| ACC-10-052 | - | UI form/list: POS Invoice Merge Log | S | 3 | `erp_accounts` | FRM-01-003 | 21 baris JS |
| ACC-10-053 | - | UI form/list: POS Opening Entry | S | 3 | `erp_accounts` | FRM-01-003 | 75 baris JS |
| ACC-10-054 | - | UI form/list: POS Profile | M | 1 | `erp_accounts_core` | FRM-01-003 | 155 baris JS |
| ACC-10-055 | - | UI form/list: POS Settings | S | 3 | `erp_accounts` | FRM-01-003 | 108 baris JS |
| ACC-10-056 | - | UI form/list: Party Link | S | 1 | `erp_accounts_core` | FRM-01-003 | 34 baris JS |
| ACC-10-057 | - | UI form/list: Payment Entry | XL | 3 | `erp_accounts` | FRM-01-003 | 2503 baris JS |
| ACC-10-058 | - | UI form/list: Payment Ledger Entry | S | 1 | `erp_accounts_core` | FRM-01-003 | 8 baris JS |
| ACC-10-059 | - | UI form/list: Payment Order | M | 3 | `erp_accounts` | FRM-01-003 | 178 baris JS |
| ACC-10-060 | - | UI form/list: Payment Reconciliation | M | 3 | `erp_accounts` | FRM-01-003 | 476 baris JS |
| ACC-10-061 | - | UI form/list: Payment Request | M | 3 | `erp_accounts` | FRM-01-003 | 290 baris JS |
| ACC-10-062 | - | UI form/list: Payment Term | S | 1 | `erp_accounts_core` | FRM-01-003 | 24 baris JS |
| ACC-10-063 | - | UI form/list: Payment Terms Template | S | 1 | `erp_accounts_core` | FRM-01-003 | 18 baris JS |
| ACC-10-064 | - | UI form/list: Pegged Currencies | S | 3 | `erp_accounts` | FRM-01-003 | 8 baris JS |
| ACC-10-065 | - | UI form/list: Period Closing Voucher | S | 3 | `erp_accounts` | FRM-01-003 | 109 baris JS |
| ACC-10-066 | - | UI form/list: Pricing Rule | M | 1 | `erp_accounts_core` | FRM-01-003 | 177 baris JS |
| ACC-10-067 | - | UI form/list: Process Deferred Accounting | S | 3 | `erp_accounts` | FRM-01-003 | 52 baris JS |
| ACC-10-068 | - | UI form/list: Process Payment Reconciliation | M | 3 | `erp_accounts` | FRM-01-003 | 164 baris JS |
| ACC-10-069 | - | UI form/list: Process Payment Reconciliation Log | S | 1 | `erp_accounts_core` | FRM-01-003 | 31 baris JS |
| ACC-10-070 | - | UI form/list: Process Period Closing Voucher | S | 3 | `erp_accounts` | FRM-01-003 | 92 baris JS |
| ACC-10-071 | - | UI form/list: Process Statement Of Accounts | M | 1 | `erp_accounts_core` | FRM-01-003 | 211 baris JS |
| ACC-10-072 | - | UI form/list: Process Subscription | S | 3 | `erp_accounts` | FRM-01-003 | 8 baris JS |
| ACC-10-073 | - | UI form/list: Promotional Scheme | S | 1 | `erp_accounts_core` | FRM-01-003 | 70 baris JS |
| ACC-10-074 | - | UI form/list: Purchase Invoice | L | 3 | `erp_accounts` | FRM-01-003 | 827 baris JS |
| ACC-10-075 | - | UI form/list: Purchase Taxes and Charges Template | S | 1 | `erp_accounts_core` | FRM-01-003 | 36 baris JS |
| ACC-10-076 | - | UI form/list: Repost Accounting Ledger | S | 3 | `erp_accounts` | FRM-01-003 | 91 baris JS |
| ACC-10-077 | - | UI form/list: Repost Payment Ledger | S | 3 | `erp_accounts` | FRM-01-003 | 80 baris JS |
| ACC-10-078 | - | UI form/list: Sales Invoice | L | 3 | `erp_accounts` | FRM-01-003 | 1335 baris JS |
| ACC-10-079 | - | UI form/list: Sales Taxes and Charges Template | S | 1 | `erp_accounts_core` | FRM-01-003 | 11 baris JS |
| ACC-10-080 | - | UI form/list: Share Transfer | S | 3 | `erp_accounts` | FRM-01-003 | 119 baris JS |
| ACC-10-081 | - | UI form/list: Share Type | S | 1 | `erp_accounts_core` | FRM-01-003 | 6 baris JS |
| ACC-10-082 | - | UI form/list: Shareholder | S | 1 | `erp_accounts_core` | FRM-01-003 | 51 baris JS |
| ACC-10-083 | - | UI form/list: Shipping Rule | S | 1 | `erp_accounts_core` | FRM-01-003 | 47 baris JS |
| ACC-10-084 | - | UI form/list: Subscription | M | 1 | `erp_accounts_core` | FRM-01-003 | 232 baris JS |
| ACC-10-085 | - | UI form/list: Subscription Plan | S | 1 | `erp_accounts_core` | FRM-01-003 | 25 baris JS |
| ACC-10-086 | - | UI form/list: Subscription Settings | S | 3 | `erp_accounts` | FRM-01-003 | 2 baris JS |
| ACC-10-087 | - | UI form/list: Tax Category | S | 1 | `erp_accounts_core` | FRM-01-003 | 6 baris JS |
| ACC-10-088 | - | UI form/list: Tax Rule | S | 1 | `erp_accounts_core` | FRM-01-003 | 42 baris JS |
| ACC-10-089 | - | UI form/list: Tax Withholding Category | S | 1 | `erp_accounts_core` | FRM-01-003 | 69 baris JS |
| ACC-10-090 | - | UI form/list: Tax Withholding Group | S | 1 | `erp_accounts_core` | FRM-01-003 | 8 baris JS |
| ACC-10-091 | - | UI form/list: Unreconcile Payment | S | 3 | `erp_accounts` | FRM-01-003 | 39 baris JS |

## ACC-11 Uji integrasi dan penerimaan modul

**Kriteria selesai:** Alur bisnis utama modul berjalan ujung ke ujung di Rust dan hasilnya cocok dengan ERPNext Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| ACC-11-001 | - | Uji alur ujung ke ujung modul Accounts (differential test vs ERPNext Python) | L | 5 | `erp_regional` | ACC-05-001, ACC-05-002, ACC-05-003, ACC-06-001, ACC-06-002, ACC-06-003, FRM-11-001 | - |
