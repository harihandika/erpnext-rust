# Sesi Accounts (branch `claude/accounts-f080c3`)

Pekerjaan modul Accounts yang tidak menunggu mesin transaksi bersama (`accounts_controller`,
`selling_controller`, `buying_controller` di `erp_transactions`). Status di bawah untuk dipindahkan sesi utama ke
`docs/rencana-kerja/status.json`; file bersama tidak diubah di sesi ini.

Commit yang lulus CI (memori + PostgreSQL): `c087993` (run 51237381188; commit sesudahnya hanya mengubah catatan ini).

## Tugas

| Tugas | Status | Catatan |
|---|---|---|
| ACC-05-021 Period Closing Voucher | selesai | Validasi tanggal, PCV sebelumnya, tanggal masa depan, akun penutup (root type, company, grup, nonaktif, beku, mata uang), freezing date. Submit: pembalikan saldo Laba Rugi per dimensi (`cost_center`, `finance_book`, `project`, dimensi akuntansi) ke akun penutup. Cancel membalik GL dan menghapus Account Closing Balance. Jalur sinkron (legacy); jalur mapreduce/background job Python tidak diport. PCV dengan transaksi stok ditolak "not supported yet". Tes: `crates/erp_accounts/tests/period_closing.rs`. |
| ACC-05-001 Account Closing Balance | selesai | Controller (kosong, seperti Python) dan pembuatan baris saat PCV submit: digabung dengan saldo PCV sebelumnya, kunci (akun, mata uang, flag PCV, dimensi), kurs reporting currency. Tes ikut `period_closing.rs`. |
| ACC-05-005 Budget | selesai | Validasi (budget against, jumlah, tahun buku/company, tanggal, duplikat, akun, applicable_for, pengeluaran yang sudah ada), alokasi distribusi bulanan, commitment version saat update-after-submit/cancel, `get_actual_expense` (pohon lft/rgt). **Belum:** cek anggaran saat posting GL/dokumen (`BudgetValidation` di `controllers/budget_controller.py`) karena dipanggil dari `accounts_controller`. Tes: `tests/budget.rs`. |
| ACC-05-007 Cost Center Allocation | selesai | Semua validasi Python; pembagian GL per persentase (pembulatan kumulatif) di `process_gl_map` untuk voucher selain PCV. Tes: `tests/budget.rs`. |
| ACC-07-029 General Ledger | selesai | Port `general_ledger.py`: pembuka/total/penutup per kelompok (akun, pihak, voucher, voucher digabung), saldo berjalan, filter akun/pihak/dimensi/finance book, ignore ERR/CR-DR notes. **Belum:** `presentation_currency` lain (ditolak), snapshot DuckDB. Tes: `tests/reports.rs`. |
| ACC-07-054 Trial Balance | selesai | Saldo pembuka dari Account Closing Balance PCV terakhir (+GL sesudahnya) atau GL; `show_net_values`, akun grup, total, saringan baris nol, batas tanggal tahun buku. **Belum:** presentation currency lain, snapshot DuckDB, cek permission Company. Tes: `tests/reports.rs`. |
| ACC-07-008 Balance Sheet | selesai | Periode (Yearly/Half-Yearly/Quarterly/Monthly, Fiscal Year atau Date Range), saldo dari ACB PCV terakhir, provisional P/L, Total (Credit), cek tahun lalu belum ditutup, unclosed P/L. **Belum:** Financial Report Template, group by dimension, presentation currency, view Growth/Margin, chart. Tes: `tests/reports.rs`. |
| ACC-07-040 Profit and Loss Statement | selesai | Pendapatan/beban tahun berjalan, "Profit for the year" per periode. Batasan sama dengan Balance Sheet. Tes: `tests/reports.rs`. |
| ACC-07-004 Accounts Receivable | dikerjakan | Inti dari Payment Ledger Entry, retur dilipat ke faktur asal, umur per rentang, payment terms (dari Payment Schedule), group by party, future payments, filter sales person/partner/customer group/territory/payment terms template, delivery notes, sales person. **Belum** (ditolak "not supported yet"): employee advance, revaluasi kurs; juga filter "(Not Set)", pembatasan User Permission, chart. Tes: `tests/reports.rs`, `tests/banking.rs`, golden `tests/receivable_golden.rs`. |
| ACC-07-002 Accounts Payable | dikerjakan | Memakai inti yang sama dengan Accounts Receivable. Golden test hanya untuk sisi Receivable. |
| ACC-05-008 Dunning | dikerjakan | Controller (validasi, bunga, biaya, total, status, superseded), pembaruan status saat Payment Entry. **Belum:** `set_party_details` (alamat/kontak), render Jinja teks surat, jadwal `update_superseded_dunnings`, pembayaran bunga/biaya lewat Payment Entry (deductions ditolak). Tes: `tests/banking.rs`. |
| ACC-06-001 `create_dunning` | selesai | Mapper Sales Invoice ke Dunning (hanya termin yang lewat jatuh tempo), endpoint whitelist dengan cek read invoice dan create Dunning. |
| ACC-09-025 endpoint `dunning.py` | dikerjakan | Logika `get_dunning_letter_text` ada (`set_letter_text`), belum diekspos sebagai metode dokumen. |
| ACC-05-004 Bank Transaction | dikerjakan | Controller: alokasi, fee, status, validasi duplikat/mata uang, lepas saat voucher dibatalkan. **Belum:** pencocokan pihak fuzzy (hanya nomor rekening/IBAN), `save_version` voucher. Tes: `tests/banking.rs`. |
| ACC-09-016 endpoint `bank_transaction.py` | dikerjakan | 3 dari 4 (`remove_payment_entries` sebagai metode dokumen belum diekspos). |
| ACC-03-002 Bank Clearance | dikerjakan | `get_payment_entries` dan `update_clearance_date` ada sebagai fungsi, belum diekspos sebagai metode dokumen. Tes: `tests/banking.rs`. |
| ACC-09-011 endpoint `bank_clearance.py` | dikerjakan | Sama: menunggu pemanggilan metode dokumen. |
| ACC-03-003 Bank Reconciliation Tool | dikerjakan | Pencocokan voucher, rekonsiliasi, auto reconcile, buat Journal/Payment Entry dari transaksi, clearance date. **Belum:** pembuatan massal, internal transfer, pencarian pasangan transfer, antrean auto reconcile, multi mata uang pada Payment Entry, permission per baris daftar, Bank Transaction Rule. |
| ACC-09-013 endpoint `bank_reconciliation_tool.py` | dikerjakan | 11 dari 19 dengan cek permission. Belum: 7 endpoint massal/internal transfer dan `auto_reconcile_vouchers` (fungsinya ada). |
| ACC-09-010 endpoint `bank_account.py` | selesai | Keempat endpoint, ada di `erp_accounts` (bukan `erp_accounts_core`); `get_list` belum disaring User Permission per baris. |
| ACC-07-010 Bank Reconciliation Statement | selesai | Entri belum clearance dan saldo rekening koran. Tes: `tests/banking.rs`. |

## Dilewati karena menunggu `accounts_controller`

- Cek anggaran saat transaksi (Budget `validate_expense_against_budget`) dan Payment Request.
- Payment schedule dari Sales/Purchase Order, uang muka, dan pembaruan `paid_amount` termin saat pembayaran
  (AR/AP mengalokasikan FIFO dari ledger seperti Python).
- Pembayaran bunga/biaya Dunning: Payment Entry belum menerima deductions.

## Permintaan / catatan untuk sesi utama

- ACC-02-007 Bank Account: helper party/company bank account kini ada di `erp_accounts::bank_reconciliation`;
  yang tersisa hanya hapus contact/address.
- ACC-07-009 Bank Clearance Summary belum dikerjakan.
- Endpoint metode dokumen (`run_doc_method`) diperlukan untuk Bank Clearance, Bank Transaction, dan Dunning.

## Catatan teknis

- Trial Balance: seperti Python, batas awal tahun untuk akun Laba Rugi hanya berlaku pada baris GL; saldo Laba
  Rugi dari Account Closing Balance PCV terakhir tetap masuk saldo pembuka.
- Laporan menghitung dalam `f64` seperti Python (nilai desimal dibaca sebagai `float`).
- `erp_accounts_core::general_ledger`: `dimension_fields`, `check_freezing_date`, `validate_frozen_account`,
  dan `cost_center_allocation` dibuat publik untuk dipakai PCV, Budget, dan laporan.
- Golden test terhadap fungsi Python asli (`tools/golden/`): `gl_report.py` (baris GL), `receivable_report.py`
  (AR per voucher/termin, future payments, group by party), `financial_reports.py` (Trial Balance dan bagian
  BS/P&L). Yang dibandingkan adalah bagian perhitungan murni; pembacaan database, daftar periode, saldo pembuka
  dari Account Closing Balance, dan AP dicek lewat tes skenario saja.
- Golden test menemukan dua beda yang sudah diperbaiki: baris kelebihan bayar per termin berumur dari tanggal
  posting, dan induk dari akun bernilai tetap tampil walau saldonya nol (baris kosong Trial Balance hanya muncul
  bila `show_zero_values`).
