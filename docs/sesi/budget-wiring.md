# Sesi budget-wiring: cek anggaran di Material Request dan posting GL

Branch: `budget-wiring` (`0ef6e62`), dari `68a2960`, dengan `bench-fixes` digabung sampai `fc7641a`. File yang
diubah: di `erp_accounts/src/` `budget.rs`, `deferred.rs`, `invoice_discounting.rs`, `journal_entry.rs`,
`payment_entry.rs`, `purchase_invoice.rs`, `repost.rs`, dan `sales_invoice.rs`; di `erp_stock/src/` `budget.rs`
(baru), `lib.rs`, `material_request.rs`, `repost.rs`, `stock_entry.rs`, `stock_reconciliation.rs`, dan `trade.rs`;
tes `erp_accounts/tests/budget.rs` dan `buy_sell_cycle.rs`.

## Status CI

- CI run 51694689963 (`0ef6e62`) hijau. Run sebelumnya, 51694439286 (`ca9fc61`), gagal.
- Bench run 51775133368 (`0ef6e62`, 25 Des): 145 ok, 0 GAGAL, 1 catatan (`old_parent`). Bench tidak membuat
  Budget, jadi hanya membuktikan alur beli-jual tidak berubah. Cek anggaran baru diuji lewat tes Rust, belum
  dibandingkan dengan Python.

## Yang dikerjakan

Port cek anggaran `general_ledger.py` dan `material_request.py` (ERPNext `d3b730007`):

- `erp_accounts::budget::make_gl_entries`: `BudgetValidation(gl_map)` sebelum posting (kecuali Accounts Settings
  memilih `use_legacy_budget_controller`), lalu `validate_expense_against_budget` untuk tiap GL Entry yang dibuat.
  Period Closing Voucher dilewati. Dipakai Journal Entry, Payment Entry, Sales dan Purchase Invoice, deferred,
  Invoice Discounting, dan Repost Accounting Ledger. `reverse_gl_entries` memeriksa pembalikan Journal Entry.
- `erp_stock::budget`: `BudgetValidation` sebelum posting GL Stock Entry, Stock Reconciliation, Purchase Receipt,
  dan Delivery Note, juga saat repost.
- Material Request `Purchase`: `BudgetValidation` saat submit bila ada Budget tersubmit yang berlaku untuk Material
  Request.

Tes: `tests/budget.rs` (aksi Stop tahunan pada Journal Entry dengan kedua pengendali) dan `tests/buy_sell_cycle.rs`
(`material_request_over_budget_is_stopped`, `stock_gl_over_budget_is_stopped`).

## Beda dengan Python

1. GL dokumen stok (di luar repost): Python selalu menjalankan `validate_expense_against_budget` untuk tiap GL Entry
   (`make_entry`), ditambah `BudgetValidation` bila pengendali lama tidak dipilih. Rust hanya menjalankan
   `BudgetValidation`, karena `erp_stock` tidak bergantung pada `erp_accounts`. Dengan pengendali lama, GL dokumen
   stok tidak diperiksa sama sekali.
2. Material Request dengan pengendali lama: Python memeriksa tiap baris. Rust menolak submit dengan pesan "not
   supported yet" bila company punya anggaran tersubmit.
3. Rust tidak mengisi `expense_account` dan `cost_center` baris Material Request dari default item; Python
   mengisinya saat simpan (`set_missing_item_details`). Baris Rust tanpa `expense_account` tidak dicocokkan dengan
   anggaran mana pun.
4. Cost Center Allocation: Python memeriksa anggaran cost center utama sebelum GL dipecah
   (`distribute_gl_based_on_cost_center_allocation`). Rust tidak.
5. `validate_expense_against_budget` di Rust: pesan tanpa rincian pengeluaran, dan aksi Warn tidak memberi
   peringatan.

## Saran status

Tidak ada tugas yang naik status.

| ID | Status | Catatan |
|---|---|---|
| TRX-04-014 | dikerjakan | `BudgetValidation` dipanggil Purchase Order, Material Request, dan posting GL. Belum ada golden test. |
| STK-05-005 | dikerjakan | Anggaran diperiksa saat submit; pengendali lama ditolak. "Belum" lainnya tetap. |
| ACC-04-008 | dikerjakan | Anggaran diperiksa saat posting; alokasi cost center sudah ada (ACC-05-007). "Belum" lainnya tetap. |
| ACC-05-005 | selesai | Catatan "Belum: hitungan Purchase Order/Material Request (`BudgetValidation`)" sudah usang; ganti dengan beda di atas. |
