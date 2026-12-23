# Sesi Accounts (branch `claude/accounts-f080c3`)

Pekerjaan modul Accounts yang tidak menunggu mesin transaksi bersama (`accounts_controller`,
`selling_controller`, `buying_controller` di `erp_transactions`). Status di bawah untuk dipindahkan sesi utama ke
`docs/rencana-kerja/status.json`; file bersama tidak diubah di sesi ini.

Commit yang lulus CI (memori + PostgreSQL): `009b279` (run 51216525187; commit sesudahnya hanya mengubah catatan ini).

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
| ACC-07-004 Accounts Receivable | dikerjakan | Inti dari Payment Ledger Entry: invoiced/paid/credit note/outstanding per voucher, retur dilipat ke faktur asal, umur per rentang, detail faktur dan pihak. **Belum** (ditolak "not supported yet"): based_on_payment_terms, group_by_party, future payments, sales person/partner, delivery notes, employee advance, revaluasi kurs, chart. Tes: `tests/reports.rs`. |
| ACC-07-002 Accounts Payable | dikerjakan | Memakai inti yang sama dengan Accounts Receivable. |

## Dilewati karena menunggu `accounts_controller`

- Cek anggaran saat transaksi (Budget `validate_expense_against_budget`) dan Payment Request/Payment Terms
  yang bergantung pada jadwal pembayaran dokumen transaksi.
- Dunning, Bank Transaction/Bank Clearance/Bank Reconciliation Tool belum dikerjakan di sesi ini (waktu habis);
  tidak bergantung pada `accounts_controller` dan bisa diambil sesi berikutnya.

## Catatan teknis

- Trial Balance: seperti Python, batas awal tahun untuk akun Laba Rugi hanya berlaku pada baris GL; saldo Laba
  Rugi dari Account Closing Balance PCV terakhir tetap masuk saldo pembuka.
- Laporan menghitung dalam `f64` seperti Python (nilai desimal dibaca sebagai `float`).
- `erp_accounts_core::general_ledger`: `dimension_fields`, `check_freezing_date`, `validate_frozen_account`,
  dan `cost_center_allocation` dibuat publik untuk dipakai PCV, Budget, dan laporan.
- Golden test Python untuk laporan belum dibuat; kebenaran dicek dengan skenario jurnal di `tests/reports.rs`
  yang angkanya dihitung dari logika Python.
