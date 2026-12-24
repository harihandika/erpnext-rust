# Sesi Accounts (branch `claude/accounts-f080c3`)

Pekerjaan modul Accounts. Status di bawah untuk dipindahkan sesi utama ke `docs/rencana-kerja/status.json`;
file bersama tidak diubah di sesi ini.

Commit kode terakhir yang lulus CI (memori + PostgreSQL): run 51508807575 (validasi POS Profile dan Pricing Rule).

Tes PostgreSQL sempat gagal "out of shared memory / max_locks_per_transaction" (runner 4 core). Perbaikannya
dibuat sesi trx-engine dan, atas izin sesi induk, di-cherry-pick apa adanya ke branch ini: `6a14536` menjadi
`dcca53d` (`crates/frappe_core/src/pg.rs`, skema tes dibuat dan dihapus bertahap; CI trx-engine run 51295397819
lulus). Ini satu-satunya perubahan `frappe_core` di branch ini. Bila trx-engine mengubah perbaikan itu lagi,
ambil versi barunya.

| Commit | Isi | Status usulan |
|---|---|---|
| `489f6c3` | Cek anggaran saat posting GL (aksi Stop) | ACC Budget: dikerjakan |
| `8af3e19` | ACC-05-030 Share Transfer, ACC-05-003 Bank Guarantee (+ `get_voucher_details`), ACC-05-006 Cashier Closing | dikerjakan |
| `d742d40` | ACC-07-049 Share Balance, ACC-07-050 Share Ledger, ACC-07-046 Sales Partners Commission, ACC-07-015 Cheques and Deposits Incorrectly Cleared | dikerjakan |
| `f293b67` | ACC-08-002 tahun buku otomatis; ACC-08-004/007/009 revaluasi kurs otomatis | dikerjakan |
| `22149a9` dan sesudahnya | ACC-05-019 Payment Order (tipe Payment Entry), ACC-06-004 `make_payment_order`, ACC-06-003 jurnal pembalik | dikerjakan |
| `4bd940f` | ACC-05-020 Payment Request (validasi, status, Payment Entry, `make_payment_request`, `make_payment_entry`), `get_payment_entry` (bagian ACC-09-037) | dikerjakan |
| `860782f` | Loyalty lewat Sales Invoice (perolehan, penukaran, GL, tier); ACC-09-033 endpoint `loyalty_program.py`, ACC-09-057 `set_loyalty_program` | endpoint selesai |
| `0b40af8` | Subscription (periode, status, invoice, batal/mulai ulang), ACC-05-025 Process Subscription, ACC-08-006 job `create_subscription_process` | dikerjakan |
| `1c922e6` | POS pada Sales Invoice: POS Profile, pembayaran, kembalian, write off, GL, sesi kasir wajib | bagian ACC-05-029: dikerjakan |
| `e7a1a33` | ACC-05-016 POS Opening Entry, ACC-05-013 POS Closing Entry (mode Sales Invoice); `get_invoices`, `get_cashiers` (bagian ACC-09-043) | dikerjakan |
| `d271eaf` | ACC-07-023 Customer Ledger Summary, ACC-07-051 Supplier Ledger Summary (belum golden test) | dikerjakan |
| `ea532d5`, `a66202b` | ACC-07-014 Cash Flow (belum golden test) | dikerjakan |
| `e660b07` | ACC-07-028 Financial Ratios (belum golden test) | dikerjakan |
| `be139d9` | ACC-07-048 Sales Register, ACC-07-043 Purchase Register (belum `include_payments`, belum golden test) | dikerjakan |
| `75beae0` | ACC-09-029 `journal_entry.py` (8 dari 9; `get_balance_for_periodic_accounting` ditolak), ACC-09-030 mapper (3 dari 4; antar company belum) | dikerjakan |
| `0b40af8`, `8af3e19` | ACC-09-059 `subscription.py` (4 dari 6; heatmap dan plan dimensions belum), ACC-09-012 `bank_guarantee.py` | 059 dikerjakan, 012 selesai |
| `078c8e3` | Endpoint: ACC-09-005 `account.py` (konversi, nomor akun, root company, parent; merge belum), ACC-09-023 `cost_center.py`, ACC-09-031, ACC-09-034, ACC-09-036, ACC-09-058, ACC-09-060, ACC-09-065, ACC-09-066, hold invoice ACC-09-052, sebagian ACC-09-067 `utils.py` | 023/031/034/036/058/060/065/066 selesai; 005/052/067 dikerjakan |
| `272a994`…`4213564` | ACC-05-031 Unreconcile Payment + ACC-09-062; ACC-05-028 Repost Payment Ledger + ACC-09-054; ACC-05-027 Repost Accounting Ledger + ACC-09-053 (tanpa preview); termin Payment Schedule ikut outstanding saat rekonsiliasi | dikerjakan; 062/054 selesai |
| `c2a4041` | ACC-07-037 POS Register, ACC-07-039 Payment Period Based On Invoice Date, ACC-07-032 Gross and Net Profit, ACC-07-041 Profitability Analysis, ACC-07-027 Dimension-wise Accounts Balance, ACC-07-012 Budget Variance (belum golden test) | dikerjakan |
| `bf9fb47` | Payment Reconciliation dari baris Journal Entry (baris dipecah); pembatalan jurnal melepas Payment Ledger hasil rekonsiliasi | ACC-03-010 dikerjakan |
| `eeff3b0`, `d1c0ae9` | Endpoint: merge akun, ACC-09-032 Ledger Merge (sinkron), ACC-09-020, 046, 045, 024, 009, 061, 001; sebagian 007 (`disable_dimension` belum), 039 (query saja), 042 (tanggal periode), 063 (`party.py`: akun, jatuh tempo, pajak, termin) | 001/009/020/024/032/045/046/061 selesai; lainnya dikerjakan |
| `cc5dc8d` | ACC-07-036/035 Item-wise Sales/Purchase Register (rincian pajak per item dihitung ulang; `Item Wise Tax Detail` tidak disimpan controller) | dikerjakan |
| `1b6ee3f`, `eb83591` | ACC-07-026/044 Delivered/Received Items To Be Billed, ACC-07-011 Billed Items To Be Received, ACC-07-033 Inactive Sales Items | dikerjakan |
| `c3ec7af` | ACC-07-016 sampai 019 Consolidated AR/AP dan Summary | dikerjakan |
| `14e4f2f`, `0f843ad` | ACC-07-047 Sales Payment Summary, ACC-07-045/042 Sales/Purchase Invoice Trends | dikerjakan |
| `24d4af9` | ACC-05-011 (GL, status Sanctioned/Disbursed/Settled dari Journal Entry, akun piutang diskonto) dan ACC-09-028 endpoint; Payment Ledger tidak mengubah sisa faktur untuk akun tanpa baris faktur itu sendiri, seperti Python | selesai |
| `faf6ee9` | ACC-03-008 Opening Invoice Creation Tool (satu transaksi, sinkron; dimensi tambahan belum) | dikerjakan |
| `7d97702`, `b32ec3d` | ACC-05-019 tipe Payment Request, ACC-06-005 `make_payment_order`, `make_payment_records` (tanpa pemecahan per termin, satu mata uang) | dikerjakan |
| `7328cbd` | ACC-06-002 transaksi antar company, 06-006 Purchase Receipt, 06-007 Stock Entry, 06-008 Delivery Note, 06-009 Maintenance Schedule (draft; tanpa alamat antar company) | dikerjakan |
| `2548d6c` | ACC-05-023 Process Payment Reconciliation (sinkron saat dipicu), ACC-02-013 Bank Transaction Rule (regex ditolak), ACC-08-001 job evaluasi aturan | dikerjakan |
| `9ee1801`, `7666bb3` | Deferred revenue/expense: ACC-05-022, ACC-04-007, ACC-04-045, ACC-08-008 (tanpa savepoint per posting dan surel; retur belum ada) | dikerjakan |
| Advance Payment Ledger | ACC-05-002: entri uang muka dari alokasi order di Payment Entry, dilepas saat batal (Journal Entry belum membuat entri uang muka) | dikerjakan |
| Alat bantu | ACC-03-004 Bisect Accounting Statements, ACC-03-006 Currency Exchange Settings (tanpa cek penyedia lewat HTTP), ACC-03-009 POS Settings | dikerjakan |
| Purchase Invoice | `is_paid` (GL pembayaran) dan write off; ACC-05-026 | dikerjakan |
| Retur | Credit note dan debit note tanpa stok (`return_against`, batas qty, `update_outstanding_for_self`, status Return/Credit Note Issued/Debit Note Issued), `make_sales_return`, `make_debit_note`. Belum: POS, baris tangguhan, Loyalty, nilai tertagih order | dikerjakan |
| Form Payment Entry | `get_outstanding_reference_documents`, `get_reference_details`, `get_party_details`, `get_party_balance`, `get_company_defaults`, `get_account_details`, `get_linked_bank_transactions`, `allocate_amount_to_references`, `set_matched_payment_requests`; bagian ACC-09-037 | dikerjakan |
| Record Payment | ACC-04-020 dan ACC-09-038 (satu mata uang, tanpa diskon dan surel) | dikerjakan |
| Endpoint form lain | Sales Invoice (mode pembayaran, loyalitas, antar company, diskonto), `get_fiscal_year_filter_field`, `get_account_balances(_coa)`, Payment Request (pesan bawaan, langganan, jadwal, pencarian), `get_plan_dimensions`, `make_inter_company_journal_entry`; bagian ACC-09-041, 055, 056, 059 | dikerjakan |
| Pricing Rule | `apply_pricing_rule`, `remove_pricing_rule_for_item`, `remove_pricing_rules`, `get_item_uoms`; ACC-09-047 | selesai |
| ACC-07-021 Consolidated Trial Balance | Grup company, gabung per nama akun, Foreign Currency Translation Reserve. Belum: company beda mata uang dan presentation currency (ditolak) | dikerjakan |
| Endpoint kecil | Account Balance Timeline (ACC-04-040, ACC-09-003), `get_billing_heatmap`, `calculate_difference_on_allocation_change` dan `get_queries_for_dimension_filters` (ACC-09-040 lengkap), `fetch_customers` dan `get_customer_emails` (bagian ACC-09-050) | selesai |
| Uang muka invoice | Tabel `advances` Sales/Purchase Invoice: `allocate_advances_automatically`, alokasi dari Payment Entry (sisa dan alokasi order) dan Journal Entry saat submit; pembayaran dilepas saat invoice dibatalkan bila diaktifkan di Accounts Settings. Belum: akun uang muka terpisah, akun pihak valuta asing; bagian ACC-04-011 | dikerjakan |
| Payment Entry multi mata uang | Kurs sumber/tujuan, `received_amount`, deductions selisih kurs/biaya bank otomatis, GL, jurnal "Exchange Gain Or Loss" per rujukan, `get_payment_entry` untuk akun bank beda mata uang; bagian ACC-05-017. Belum: pajak, diskon termin, Payment Reconciliation dan uang muka pada akun valuta asing (ditolak) | dikerjakan |
| Mode POS Invoice | ACC-05-014 POS Invoice, ACC-05-015 Merge Log, POS Closing Entry mode POS Invoice (Sales Invoice gabungan). Belum: retur POS Invoice, penukaran loyalty, stok/bundle, gabung per Customer Group | dikerjakan |
| Endpoint POS dan form | `update_payments`, `set_missing_values`, `make_merge_log` (bagian ACC-09-044), Sales Invoice `set_missing_values` (bagian 09-056), `address_query` (bagian 09-002) | dikerjakan |
| Bagan akun dan dimensi | `get_chart`, `get_charts_for_country`, `build_tree_from_json`, `validate_bank_account` (ACC-09-006, hanya bagan standar), `utils.get_coa` (bagian 09-067), `disable_dimension` (ACC-09-007 lengkap) | 007 selesai; 006/067 dikerjakan |
| Master | ACC-02-030 POS Profile (tanpa default user `is_pos`), ACC-02-034 validasi Pricing Rule | dikerjakan |

Laporan-laporan ini belum punya golden test terhadap Python.

Catatan untuk tugas di atas:

- Unreconcile Payment: jurnal selisih kurs lama untuk retur (data warisan) dan Advance Payment Ledger belum.
- Repost berjalan sinkron saat submit (Python memakai antrean).

- `run_ledger_health_checks` (ACC-08-005) belum bisa: Ledger Health memakai penamaan `autoincrement` yang belum
  didukung `frappe_core`.
- Payment Request belum punya: payment gateway, email, portal, permintaan per baris jadwal pembayaran, loyalty.
  `get_payment_entry` belum untuk mata uang berbeda, diskon termin, Dunning, dan retur.
- Loyalty berbeda dari Python pada satu hal: poin yang sudah ditukar mengurangi sisa lot (di Python
  `get_redemption_details` menjumlahkan angka negatif sehingga lot bertambah). Belum: retur, POS, `auto_opt_in`.
- Subscription: controllernya ada di `erp_accounts` (pembungkus `Billing`) karena doctype-nya di
  `erp_accounts_core`; method dokumen diekspos sebagai `...subscription.subscription.<method>` dengan `name`.
  Belum: dimensi akuntansi, deferred lewat langganan, heatmap, harga lewat Pricing Rule.
- POS: hanya mode Sales Invoice (bawaan POS Settings). Belum: POS Invoice dan Merge Log (ACC-05-014/015),
  antrean dan `retry` closing, penukaran loyalty di POS, stok.

## Tugas

| Tugas | Status | Catatan |
|---|---|---|
| ACC-05-021 Period Closing Voucher | selesai | Validasi tanggal, PCV sebelumnya, tanggal masa depan, akun penutup (root type, company, grup, nonaktif, beku, mata uang), freezing date. Submit: pembalikan saldo Laba Rugi per dimensi (`cost_center`, `finance_book`, `project`, dimensi akuntansi) ke akun penutup. Cancel membalik GL dan menghapus Account Closing Balance. Jalur sinkron (legacy); jalur mapreduce/background job Python tidak diport. PCV dengan transaksi stok ditolak "not supported yet". Tes: `crates/erp_accounts/tests/period_closing.rs`. |
| ACC-05-001 Account Closing Balance | selesai | Controller (kosong, seperti Python) dan pembuatan baris saat PCV submit: digabung dengan saldo PCV sebelumnya, kunci (akun, mata uang, flag PCV, dimensi), kurs reporting currency. Tes ikut `period_closing.rs`. |
| ACC-05-005 Budget | selesai | Validasi (budget against, jumlah, tahun buku/company, tanggal, duplikat, akun, applicable_for, pengeluaran yang sudah ada), alokasi distribusi bulanan, commitment version saat update-after-submit/cancel, `get_actual_expense` (pohon lft/rgt). Cek saat posting (`validate_expense_against_budget`, `489f6c3`, belum lulus CI): aksi Stop tahunan dan akumulasi bulanan, pohon dimensi, role pengecualian. **Belum:** hitungan Purchase Order/Material Request (`BudgetValidation`), peringatan Warn, rincian pengeluaran pada pesan. Tes: `tests/budget.rs`. |
| ACC-05-007 Cost Center Allocation | selesai | Semua validasi Python; pembagian GL per persentase (pembulatan kumulatif) di `process_gl_map` untuk voucher selain PCV. Tes: `tests/budget.rs`. |
| ACC-07-029 General Ledger | selesai | Port `general_ledger.py`: pembuka/total/penutup per kelompok (akun, pihak, voucher, voucher digabung), saldo berjalan, filter akun/pihak/dimensi/finance book, ignore ERR/CR-DR notes. **Belum:** `presentation_currency` lain (ditolak), snapshot DuckDB. Tes: `tests/reports.rs`. |
| ACC-07-054 Trial Balance | selesai | Saldo pembuka dari Account Closing Balance PCV terakhir (+GL sesudahnya) atau GL; `show_net_values`, akun grup, total, saringan baris nol, batas tanggal tahun buku. **Belum:** presentation currency lain, snapshot DuckDB, cek permission Company. Tes: `tests/reports.rs`. |
| ACC-07-008 Balance Sheet | selesai | Periode (Yearly/Half-Yearly/Quarterly/Monthly, Fiscal Year atau Date Range), saldo dari ACB PCV terakhir, provisional P/L, Total (Credit), cek tahun lalu belum ditutup, unclosed P/L. **Belum:** Financial Report Template, group by dimension, presentation currency, view Growth/Margin, chart. Tes: `tests/reports.rs`. |
| ACC-07-040 Profit and Loss Statement | selesai | Pendapatan/beban tahun berjalan, "Profit for the year" per periode. Batasan sama dengan Balance Sheet. Tes: `tests/reports.rs`. |
| ACC-07-004 Accounts Receivable | dikerjakan | Inti dari Payment Ledger Entry, retur dilipat ke faktur asal, umur per rentang, payment terms (dari Payment Schedule), group by party, future payments, filter sales person/partner/customer group/territory/payment terms template, delivery notes, sales person. **Belum** (ditolak "not supported yet"): employee advance, revaluasi kurs; juga filter "(Not Set)", pembatasan User Permission, chart. Tes: `tests/reports.rs`, `tests/banking.rs`, golden `tests/receivable_golden.rs`. |
| ACC-07-002 Accounts Payable | dikerjakan | Memakai inti yang sama dengan Accounts Receivable; golden test kini mencakup sisi Payable. Batasan sama dengan Receivable. |
| ACC-05-008 Dunning | dikerjakan | Controller (validasi, bunga, biaya, total, status, superseded), pembaruan status saat Payment Entry. **Belum:** `set_party_details` (alamat/kontak), render Jinja teks surat, jadwal `update_superseded_dunnings`, cek Dunning penerus yang sudah lunas. Bunga/biaya kini bisa dibayar lewat deductions Payment Entry. Tes: `tests/banking.rs`. |
| ACC-06-001 `create_dunning` | selesai | Mapper Sales Invoice ke Dunning (hanya termin yang lewat jatuh tempo), endpoint whitelist dengan cek read invoice dan create Dunning. |
| ACC-09-025 endpoint `dunning.py` | selesai | `get_dunning_letter_text` diekspos dengan cek permission; bahasa diisi dan body/closing dikosongkan bila teks tidak ada. Render Jinja belum. |
| ACC-05-004 Bank Transaction | dikerjakan | Controller: alokasi, fee, status, validasi duplikat/mata uang, lepas saat voucher dibatalkan. **Belum:** pencocokan pihak fuzzy (hanya nomor rekening/IBAN), `save_version` voucher. Tes: `tests/banking.rs`. |
| ACC-09-016 endpoint `bank_transaction.py` | selesai | 4 dari 4, termasuk `remove_payment_entries` (metode dokumen didaftarkan sebagai metode biasa). |
| ACC-03-002 Bank Clearance | selesai | `get_payment_entries` dan `update_clearance_date`, kini diekspos sebagai metode dengan `docs`/`doc`. Tes: `tests/banking.rs`. |
| ACC-09-011 endpoint `bank_clearance.py` | selesai | 2 dari 2, dengan cek permission. |
| ACC-03-003 Bank Reconciliation Tool | dikerjakan | Pencocokan voucher, rekonsiliasi, auto reconcile, buat Journal/Payment Entry dan internal transfer (satuan dan massal), pencarian pasangan transfer. **Belum:** antrean auto reconcile (berjalan sinkron), multi mata uang, dimensi selain `cost_center`/`project` pada buat massal, permission per baris daftar, Bank Transaction Rule. |
| ACC-09-013 endpoint `bank_reconciliation_tool.py` | selesai | 19 dari 19 dengan cek permission. |
| ACC-09-010 endpoint `bank_account.py` | selesai | Keempat endpoint, ada di `erp_accounts` (bukan `erp_accounts_core`); `get_list` belum disaring User Permission per baris. |
| ACC-07-010 Bank Reconciliation Statement | selesai | Entri belum clearance dan saldo rekening koran. Tes: `tests/banking.rs`. |
| ACC-07-009 Bank Clearance Summary | dikerjakan | Port lengkap (Journal Entry, Payment Entry, Purchase Invoice tunai, pembayaran POS). Belum dibandingkan dengan Python (golden). |
| ACC-02-005 Accounting Period | selesai | `closed_documents` terisi otomatis saat before_insert; dokumen pada periode tertutup ditolak saat disimpan. Tes: `tests/banking.rs`. |
| ACC-09-008 endpoint `accounting_period.py` | selesai | `get_doctypes_for_closing`. |
| ACC-08-010 validasi periode saat simpan dokumen | dikerjakan | `validate_accounting_period_on_doc_save` dipanggil dari `validate` Sales/Purchase Invoice, Journal Entry, Payment Entry, Dunning, dan PCV. **Belum:** doctype stok/aset (modul lain); framework belum punya `doc_events`. |
| ACC-05-009 Exchange Rate Revaluation | dikerjakan | Saldo akun valuta asing dari GL, dokumen (submit/cancel), jurnal revaluasi, jurnal saldo nol, jurnal pembalik. **Beda dari Python:** ditolak bila kurs tidak ada (Python memakai 0). **Belum:** job revaluasi otomatis, differential test. Tes: `tests/revaluation.rs`. |
| ACC-09-026 endpoint `exchange_rate_revaluation.py` | selesai | 5 dari 5 dengan cek permission. Tes: `tests/revaluation.rs`. |
| ACC-05-017 Payment Entry | dikerjakan | Terima/bayar/internal transfer satu mata uang, deductions (biaya bank, Dunning) dan Difference Amount, uang muka Sales/Purchase Order (`advance_paid`), alokasi per termin (`paid_amount` Payment Schedule), default akun dan nama pihak, supplier diblokir/pihak beku. **Belum:** multi mata uang dan selisih kurs, pajak, diskon termin, uang muka di akun terpisah, referensi Journal Entry, Payment Request. Tes: `tests/invoice_payment.rs`, `tests/buy_sell_cycle.rs`. |
| ACC-05-012 Journal Entry | dikerjakan | Referensi Sales/Purchase Invoice (outstanding, status, Dunning) dan Sales/Purchase Order (uang muka), seperti `JournalEntryReferenceValidator`. **Belum:** pajak, aset, inter company, invoice discounting, batas kredit, `get_outstanding_invoices`. |
| ACC-05-029 Sales Invoice, ACC-05-026 Purchase Invoice | dikerjakan | Kini memakai `set_missing_values` dan `accounts_controller::validate`: default pihak, harga dari Item Price, Pricing Rule, jadwal pembayaran dari template atau Order, validasi price list/tahun buku/pajak/pihak, job `update_invoice_status`. **Belum:** update stock, retur, uang muka (`advances`), write off non-POS, deferred, aset tetap, pemotongan pajak, batas kredit. |
| ACC-03-010 Payment Reconciliation | dikerjakan | Payment Entry terhadap Sales/Purchase Invoice: ambil data, alokasi, validasi, rekonsiliasi (referensi ditambahkan, Payment Ledger diposting ulang, GL tetap); pembatalan pembayaran melepas entrinya. **Belum:** Journal Entry, nota debit/kredit, order, selisih kurs, dimensi, Process Payment Reconciliation. Tes: `tests/banking.rs`. |
| ACC-09-040 endpoint `payment_reconciliation.py` | selesai | 6 dari 6. |
| ACC-07-024 Day Book | dikerjakan | Port lengkap, termasuk baris anak `detailed`. Belum golden test. Tes: `tests/banking.rs`. |
| ACC-07-038 Payment Ledger | dikerjakan | Port lengkap, termasuk pembatasan User Permission atas pihak. Belum golden test. |
| ACC-07-056 Trial Balance for Party | dikerjakan | Port lengkap kecuali pembatasan Company Restriction master. Belum golden test. |
| ACC-07-057 Voucher-wise Balance | dikerjakan | Port lengkap. Belum golden test. |
| ACC-07-005 Accounts Receivable Summary | dikerjakan | Di atas laporan rinci: total per pihak, uang muka, saldo GL dan selisih, future payments, umur. Batasan sama dengan Accounts Receivable. Belum golden test. Tes: `tests/banking.rs`. |
| ACC-07-003 Accounts Payable Summary | dikerjakan | Sama, sisi Payable. Belum golden test dan belum ada tes skenario sendiri. |
| ACC-07-001 Account Balance | dikerjakan | `get_balance_on` per akun (akun grup menjumlahkan turunan, akun laba rugi sejak awal tahun buku). Belum golden test. |
| ACC-07-055 Trial Balance (Simple) | dikerjakan | Query Report diport sebagai Script Report. Belum golden test. |
| ACC-07-034 Invalid Ledger Entries | dikerjakan | Port lengkap; voucher dari DocType yang tidak terdaftar dilewati (Python gagal). Belum golden test. |
| ACC-07-030 General and Payment Ledger Comparison | dikerjakan | Port lengkap, termasuk pelipatan alokasi hasil rekonsiliasi dan pembatasan pihak. Belum golden test. |

## Sisa yang dulu menunggu `accounts_controller`

- Payment Request (ACC-05-020).
- Uang muka yang dialokasikan dari tabel `advances` invoice.
- Payment Reconciliation dari Journal Entry (referensi invoice di Journal Entry sudah ada).

## Permintaan / catatan untuk sesi utama

- ACC-02-007 Bank Account: helper party/company bank account kini ada di `erp_accounts::bank_reconciliation`;
  yang tersisa hanya hapus contact/address.
- `frappe_core` belum punya `run_doc_method`; metode dokumen (Bank Clearance, Bank Transaction, Revaluation,
  Payment Reconciliation) didaftarkan sebagai metode biasa yang menerima `docs`/`doc`.
- `frappe_core` belum punya `doc_events` lintas modul; validasi Accounting Period dipanggil dari tiap controller
  Accounts, modul stok/aset perlu memanggil `erp_accounts_core::general_ledger::validate_accounting_period_on_doc_save`.

- `erp_accounts_core`: Advance Payment Ledger Entry belum ditulis saat posting GL; `advance_paid` order dihitung
  dari referensi Payment Entry dan Journal Entry (`common::set_advance_paid`).
- `erp_accounts::register` kini memanggil `erp_transactions::register` (job `update_invoice_status` dan endpoint
  controller transaksi); crate lain tidak perlu mendaftarkannya lagi.
- Sales Order (`erp_selling`) dan Purchase Order (`erp_buying`) belum memanggil `set_missing_values` dan
  `accounts_controller::validate` (Pricing Rule, jadwal pembayaran order): di luar crate sesi ini.
- `frappe_core` belum punya `msgprint`: pesan Pricing Rule dan peringatan anggaran (aksi Warn) dibuang.

## Belum dikerjakan

- Laporan: Consolidated Financial Statement, Custom Financial Statement, Gross Profit,
  Calculated Discount Mismatch (menunggu Version), Asset Depreciation (menunggu modul aset).
- Endpoint yang tertahan sarana yang belum ada: impor rekening koran dan bagan akun (pembacaan berkas), surel
  dan PDF (Payment Request, Process Statement Of Accounts, Cheque Print), alamat (render Address Template).
- POS Invoice dan Merge Log, Payment Reconciliation untuk nota dan selisih kurs.
- ACC-10 (UI) dan ACC-11-001 (uji banding dengan server Python).

## Catatan teknis

- Trial Balance: seperti Python, batas awal tahun untuk akun Laba Rugi hanya berlaku pada baris GL; saldo Laba
  Rugi dari Account Closing Balance PCV terakhir tetap masuk saldo pembuka.
- Laporan menghitung dalam `f64` seperti Python (nilai desimal dibaca sebagai `float`).
- `erp_accounts_core::general_ledger`: `dimension_fields`, `check_freezing_date`, `validate_frozen_account`,
  dan `cost_center_allocation` dibuat publik untuk dipakai PCV, Budget, dan laporan.
- Golden test terhadap fungsi Python asli (`tools/golden/`): `gl_report.py` (baris GL), `receivable_report.py`
  (AR dan AP per voucher/termin, future payments, group by party), `financial_reports.py` (Trial Balance dan bagian
  BS/P&L), `report_data.py` dengan `fake_qb.py` (daftar periode, saldo pembuka Trial Balance dari Account Closing
  Balance dan GL, Balance Sheet utuh termasuk provisional P/L).
- Golden test menemukan dua beda yang sudah diperbaiki: baris kelebihan bayar per termin berumur dari tanggal
  posting, dan induk dari akun bernilai tetap tampil walau saldonya nol (baris kosong Trial Balance hanya muncul
  bila `show_zero_values`).
- Permintaan ke trx-engine (frappe_core): `PgStore::update` memakai `where name = $n::text`, sehingga dokumen bernama bigint (`autoname: autoincrement`, mis. Bisect Nodes) tidak bisa diubah; dan penomoran autoincrement sendiri belum ada. Sementara Bisect menulis ulang baris (delete + insert).

Sisa yang masih bisa dikerjakan saat sesi berhenti (batas pemakaian): ACC-02-003 Accounting Dimension (buat Custom
Field), ACC-02-037 Promotional Scheme, ACC-02-020 Financial Report Template, ACC-07-020 Consolidated Financial
Statement, ACC-09-027/048, `item_query` POS. Process Period Closing Voucher (ACC-05-024, 09-049) hanya jalur antre;
PCV di sini memposting sinkron, perlu diputuskan apakah diperlukan.
