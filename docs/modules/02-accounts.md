# 02. Accounts

**Crate Rust:** `erp_accounts_core + erp_accounts`  
**Folder sumber:** `erpnext/accounts/`  
**Kompleksitas rewrite:** Sangat tinggi

## Fungsi

Akuntansi dan keuangan: bagan akun, buku besar (GL Entry), buku piutang/hutang (Payment Ledger Entry), faktur penjualan dan pembelian, Payment Entry, Journal Entry, bank dan rekonsiliasi, pajak (template, withholding), POS, langganan, budget, penutupan periode, dan laporan keuangan.

## Ukuran

| Metrik | Nilai |
|---|---|
| DocType | 190 (99 child table) |
| DocType submittable | 31 |
| Laporan | 57 |
| Python (non-tes) | 88,409 baris |
| Python tes | 82,536 baris |
| JS/TS/Vue | 19,230 baris |
| Endpoint API (@frappe.whitelist) | 246 |

## Alur bisnis utama

- Dokumen yang di-submit memanggil make_gl_entries(), yang memposting GL Entry dan Payment Ledger Entry.
- Sales Invoice/Purchase Invoice bisa sekaligus memposting stok (update_stock), sehingga Accounts juga memanggil Stock.
- Payment Entry/Journal Entry merekonsiliasi faktur lewat Payment Ledger Entry (alokasi, unreconcile).
- Period Closing Voucher dan Account Closing Balance menutup periode akuntansi.
- Repost Accounting Ledger dan Repost Payment Ledger membangun ulang ledger untuk dokumen backdated.

## DocType

Tipe: **T** transaksi (submittable: Draft -> Submitted -> Cancelled), **M** master, **S** settings/single, **P** pohon.

| DocType | Tipe | Field | Baris .py | Child table | Crate |
|---|---|---|---|---|---|
| Account Closing Balance | T | 16 | 221 | - | `erp_accounts_core` |
| Advance Payment Ledger Entry | T | 11 | 50 | - | `erp_accounts_core` |
| Bank Guarantee | T | 30 | 86 | - | `erp_accounts` |
| Bank Transaction | T | 37 | 588 | Bank Transaction Payments | `erp_accounts` |
| Budget | T | 41 | 973 | Budget Distribution | `erp_accounts` |
| Cashier Closing | T | 12 | 73 | Cashier Closing Payments | `erp_accounts` |
| Cost Center Allocation | T | 7 | 228 | Cost Center Allocation Percentage | `erp_accounts` |
| Dunning | T | 55 | 743 | Overdue Payment | `erp_accounts` |
| Exchange Rate Revaluation | T | 13 | 754 | Exchange Rate Revaluation Account | `erp_accounts` |
| GL Entry | T | 46 | 495 | - | `erp_accounts_core` |
| Invoice Discounting | T | 22 | 395 | Discounted Invoice | `erp_accounts` |
| Journal Entry | T | 74 | 1382 | Journal Entry Account, Tax Withholding Entry | `erp_accounts` |
| POS Closing Entry | T | 31 | 553 | POS Closing Entry Detail, POS Closing Entry Taxes, POS Invoice Reference, Sales Invoice Reference | `erp_accounts` |
| POS Invoice | T | 188 | 1302 | Item Wise Tax Detail, POS Invoice Item, Packed Item, Payment Schedule, Pricing Rule Detail, Sales Invoice Advance, Sales Invoice Payment, Sales Invoice Timesheet, Sales Taxes and Charges, Sales Team | `erp_accounts` |
| POS Invoice Merge Log | T | 15 | 833 | POS Invoice Reference | `erp_accounts` |
| POS Opening Entry | T | 16 | 161 | POS Opening Entry Detail | `erp_accounts` |
| Payment Entry | T | 105 | 4037 | Advance Taxes and Charges, Payment Entry Deduction, Payment Entry Reference, Tax Withholding Entry | `erp_accounts` |
| Payment Ledger Entry | T | 20 | 183 | - | `erp_accounts_core` |
| Payment Order | T | 12 | 611 | Payment Order Reference | `erp_accounts` |
| Payment Request | T | 49 | 2228 | Payment Reference, Subscription Plan Detail | `erp_accounts` |
| Period Closing Voucher | T | 12 | 1056 | - | `erp_accounts` |
| Process Deferred Accounting | T | 8 | 68 | - | `erp_accounts` |
| Process Payment Reconciliation | T | 20 | 578 | - | `erp_accounts` |
| Process Period Closing Voucher | T | 9 | 670 | Process Period Closing Voucher Detail | `erp_accounts` |
| Process Subscription | T | 3 | 53 | - | `erp_accounts` |
| Purchase Invoice | T | 199 | 1171 | Item Wise Tax Detail, Payment Schedule, Pricing Rule Detail, Purchase Invoice Advance, Purchase Invoice Item, Purchase Receipt Item Supplied, Purchase Taxes and Charges, Tax Withholding Entry | `erp_accounts` |
| Repost Accounting Ledger | T | 12 | 534 | Repost Accounting Ledger Items | `erp_accounts` |
| Repost Payment Ledger | T | 12 | 135 | Repost Payment Ledger Items | `erp_accounts` |
| Sales Invoice | T | 238 | 1552 | Item Wise Tax Detail, Packed Item, Payment Schedule, Pricing Rule Detail, Sales Invoice Advance, Sales Invoice Item, Sales Invoice Payment, Sales Invoice Timesheet, Sales Taxes and Charges, Sales Team, Tax Withholding Entry | `erp_accounts` |
| Share Transfer | T | 26 | 382 | - | `erp_accounts` |
| Unreconcile Payment | T | 6 | 422 | Unreconcile Payment Entries | `erp_accounts` |
| Account | M P | 21 | 872 | - | `erp_accounts_core` |
| Account Category | M | 4 | 96 | - | `erp_accounts_core` |
| Accounting Dimension | M | 5 | 486 | Accounting Dimension Detail | `erp_accounts_core` |
| Accounting Dimension Filter | M | 13 | 151 | Allowed Dimension, Applicable On Account | `erp_accounts_core` |
| Accounting Period | M | 9 | 153 | Closed Document | `erp_accounts_core` |
| Bank | M | 13 | 37 | Bank Transaction Mapping | `erp_accounts_core` |
| Bank Account | M | 30 | 237 | - | `erp_accounts_core` |
| Bank Account Balance | M | 4 | 42 | - | `erp_accounts_core` |
| Bank Account Subtype | M | 1 | 20 | - | `erp_accounts_core` |
| Bank Account Type | M | 1 | 21 | - | `erp_accounts_core` |
| Bank Statement Import | M | 27 | 466 | - | `erp_accounts_core` |
| Bank Statement Import Log | M | 24 | 1413 | Bank Statement Import Log Column Map | `erp_accounts_core` |
| Bank Transaction Rule | M | 19 | 324 | Bank Transaction Rule Accounts, Bank Transaction Rule Description Conditions | `erp_accounts_core` |
| Bisect Nodes | M | 9 | 29 | - | `erp_accounts_core` |
| Cheque Print Template | M | 40 | 282 | - | `erp_accounts_core` |
| Cost Center | M P | 11 | 161 | - | `erp_accounts_core` |
| Coupon Code | M | 15 | 69 | - | `erp_accounts_core` |
| Dunning Type | M | 14 | 167 | Dunning Letter Text | `erp_accounts_core` |
| Finance Book | M | 1 | 20 | - | `erp_accounts_core` |
| Financial Report Template | M | 7 | 201 | Financial Report Row | `erp_accounts_core` |
| Fiscal Year | M | 7 | 155 | Fiscal Year Company | `erp_accounts_core` |
| Item Tax Template | M | 6 | 83 | Item Tax Template Detail | `erp_accounts_core` |
| Journal Entry Template | M | 10 | 87 | Journal Entry Template Account | `erp_accounts_core` |
| Ledger Health | M | 5 | 77 | - | `erp_accounts_core` |
| Ledger Merge | M | 11 | 105 | Ledger Merge Accounts | `erp_accounts_core` |
| Loyalty Point Entry | M | 12 | 70 | - | `erp_accounts_core` |
| Loyalty Program | M | 22 | 249 | Loyalty Program Collection | `erp_accounts_core` |
| Mode of Payment | M | 4 | 88 | Mode of Payment Account | `erp_accounts_core` |
| Monthly Distribution | M | 3 | 84 | Monthly Distribution Percentage | `erp_accounts_core` |
| POS Profile | M | 80 | 358 | POS Customer Group, POS Item Group, POS Payment Method, POS Profile User | `erp_accounts_core` |
| Party Link | M | 5 | 79 | - | `erp_accounts_core` |
| Payment Term | M | 15 | 38 | - | `erp_accounts_core` |
| Payment Terms Template | M | 3 | 55 | Payment Terms Template Detail | `erp_accounts_core` |
| Pricing Rule | M | 88 | 1031 | Pricing Rule Brand, Pricing Rule Item Code, Pricing Rule Item Group | `erp_accounts_core` |
| Process Payment Reconciliation Log | M | 13 | 31 | Process Payment Reconciliation Log Allocations | `erp_accounts_core` |
| Process Statement Of Accounts | M | 58 | 618 | PSOA Cost Center, PSOA Project, Process Statement Of Accounts CC, Process Statement Of Accounts Customer | `erp_accounts_core` |
| Promotional Scheme | M | 37 | 516 | Campaign Item, Customer Group Item, Customer Item, Pricing Rule Brand, Pricing Rule Item Code, Pricing Rule Item Group, Promotional Scheme Price Discount, Promotional Scheme Product Discount, Sales Partner Item, Supplier Group Item, Supplier Item, Territory Item | `erp_accounts_core` |
| Purchase Taxes and Charges Template | M | 8 | 42 | Purchase Taxes and Charges | `erp_accounts_core` |
| Sales Taxes and Charges Template | M | 8 | 104 | Sales Taxes and Charges | `erp_accounts_core` |
| Share Type | M | 2 | 21 | - | `erp_accounts_core` |
| Shareholder | M | 15 | 85 | Share Balance | `erp_accounts_core` |
| Shipping Rule | M | 20 | 296 | Shipping Rule Condition, Shipping Rule Country | `erp_accounts_core` |
| Subscription | M | 40 | 1067 | Subscription Plan Detail | `erp_accounts_core` |
| Subscription Plan | M | 19 | 104 | - | `erp_accounts_core` |
| Tax Category | M | 2 | 21 | - | `erp_accounts_core` |
| Tax Rule | M | 30 | 271 | - | `erp_accounts_core` |
| Tax Withholding Category | M | 12 | 255 | Tax Withholding Account, Tax Withholding Rate | `erp_accounts_core` |
| Tax Withholding Group | M | 1 | 20 | - | `erp_accounts_core` |
| Accounts Settings | S | 113 | 279 | Repost Allowed Types | `erp_accounts_core` |
| Bank Clearance | S | 10 | 456 | Bank Clearance Detail | `erp_accounts` |
| Bank Reconciliation Tool | S | 16 | 1774 | - | `erp_accounts` |
| Bisect Accounting Statements | S | 27 | 227 | - | `erp_accounts` |
| Chart of Accounts Importer | S | 5 | 550 | - | `erp_accounts` |
| Currency Exchange Settings | S | 13 | 207 | Currency Exchange Settings Details, Currency Exchange Settings Result | `erp_accounts` |
| Ledger Health Monitor | S | 7 | 28 | Ledger Health Monitor Company | `erp_accounts` |
| Opening Invoice Creation Tool | S | 11 | 397 | Opening Invoice Creation Tool Item | `erp_accounts` |
| POS Settings | S | 6 | 199 | POS Field, POS Search Fields | `erp_accounts` |
| Payment Reconciliation | S | 38 | 1012 | Payment Reconciliation Allocation, Payment Reconciliation Invoice, Payment Reconciliation Payment | `erp_accounts` |
| Pegged Currencies | S | 2 | 22 | Pegged Currency Details | `erp_accounts` |
| Subscription Settings | S | 3 | 22 | - | `erp_accounts` |

Child table tanpa induk di modul mana pun (mungkin dipakai lewat kode atau sudah usang): Budget Account, Loyalty Point Entry Redemption, Subscription Invoice.

## Laporan

- **Query Report** (1): Trial Balance (Simple)
- **Script Report** (56): Account Balance, Accounts Payable, Accounts Payable Summary, Accounts Receivable, Accounts Receivable Summary, Asset Depreciation Ledger, Asset Depreciations and Balances, Balance Sheet, Bank Clearance Summary, Bank Reconciliation Statement, Billed Items To Be Received, Budget Variance Report, Calculated Discount Mismatch, Cash Flow, Cheques and Deposits Incorrectly cleared, Consolidated Accounts Payable, Consolidated Accounts Payable Summary, Consolidated Accounts Receivable, Consolidated Accounts Receivable Summary, Consolidated Financial Statement, Consolidated Trial Balance, Custom Financial Statement, Customer Ledger Summary, Day Book, Deferred Revenue and Expense, Delivered Items To Be Billed, Dimension-wise Accounts Balance Report, Financial Ratios, General Ledger, General and Payment Ledger Comparison, Gross Profit, Gross and Net Profit Report, Inactive Sales Items, Invalid Ledger Entries, Item-wise Purchase Register, Item-wise Sales Register, POS Register, Payment Ledger, Payment Period Based On Invoice Date, Profit and Loss Statement, Profitability Analysis, Purchase Invoice Trends, Purchase Register, Received Items To Be Billed, Sales Invoice Trends, Sales Partners Commission, Sales Payment Summary, Sales Register, Share Balance, Share Ledger, Supplier Ledger Summary, TDS Computation Summary, Tax Withholding Details, Trial Balance, Trial Balance for Party, Voucher-wise Balance

## Ketergantungan

- **Import Python ke modul lain** (jumlah baris import): stock (53), controllers (33), setup (24), selling (14), assets (9), exceptions (6), utilities (6), buying (3), projects (2), deprecation_dumpster (1), manufacturing (1)
- **Field Link/Table ke DocType modul lain**: frappe/core (135), Setup (115), Stock (43), Projects (27), Selling (22), Buying (9), Assets (5), Regional (1)
- **Dependensi crate yang diusulkan**: erp_accounts_core, erp_party, erp_setup, erp_stock_core, erp_transactions, frappe_core

## File inti yang harus dipelajari

- `erpnext/accounts/general_ledger.py`
- `erpnext/accounts/utils.py`
- `erpnext/accounts/party.py`
- `erpnext/accounts/deferred_revenue.py`
- `erpnext/accounts/doctype/pricing_rule/utils.py`
- `erpnext/accounts/report/financial_statements.py`
- `erpnext/accounts/doctype/payment_entry/payment_entry.py`

Controller DocType terbesar: Payment Entry (4037 baris), Payment Request (2228 baris), Bank Reconciliation Tool (1774 baris), Tax Withholding Entry (1607 baris), Sales Invoice (1552 baris), Bank Statement Import Log (1413 baris), Journal Entry (1382 baris), POS Invoice (1302 baris).

## Catatan untuk rewrite Rust

- Pakai decimal (rust_decimal), jangan f64. Aturan pembulatan harus meniru flt()/precision Frappe persis per field dan mata uang, kalau tidak hasil GL tidak akan cocok.
- GL Entry dan Payment Ledger Entry bersifat append-only. Pembatalan dilakukan dengan entri pembalik (is_cancelled), bukan delete.
- Pisahkan jadi dua crate: erp_accounts_core (master + ledger, dipakai Stock/Assets) dan erp_accounts (dokumen seperti invoice dan payment), agar tidak terjadi siklus dengan Stock.
- Accounting Dimension menambah kolom dinamis ke banyak DocType saat runtime. Ini butuh dukungan custom field di frappe_core.
