# Sesi stock

Branch `claude/stock-d33655`. Crate `erp_stock_core` dan `erp_stock`. Commit CI lulus (memori dan PostgreSQL):
`b1a76ab` (run 51236529716).

**CI terhenti (2026-12-23):** GitHub menolak job karena pembayaran akun gagal atau batas belanja habis (run
51289579647). Commit kode sesudah `b1a76ab` **belum lulus CI**:

- Run 51288486866: Format dan Clippy lulus; tes memori lulus semua kecuali satu tes baru di
  `crates/erp_stock/tests/trade.rs` (termasuk `erp_accounts/tests/buy_sell_cycle.rs` yang lulus).
- Tes itu diperbaiki di commit "Tes trade: Delivery Note butuh price list", belum dijalankan.
- Tes PostgreSQL belum pernah jalan untuk perubahan mesin transaksi.
- Setelah billing beres: `gh run rerun 51289579647`.

| Tugas | Status | Catatan |
|---|---|---|
| STK-02-005 Item | dikerjakan | `erp_stock_core::item`: autoname (naming series/Item Code), validasi UOM dan faktor konversi, tipe item, naming series serial/batch, stok awal, shelf life, BOM, kode pelanggan, pajak, barcode, reorder, varian (atribut, rentang numerik, duplikat), aset tetap, sampel, default per company, kunci field setelah ada transaksi/SLE, valuasi; `on_update` menyalin nama/deskripsi/brand ke Item Price; `on_trash` menghapus Bin, Item Price, dan varian. Belum: Stock Reconciliation stok awal, Item Price otomatis dari `standard_rate`, `update_variants`, kode varian otomatis, varian manufacturer, rename/merge, checksum barcode. |
| STK-02-001 Batch | dikerjakan | `erp_stock_core::batch`: nomor batch unik per Item (tanpa beda huruf besar/kecil), penamaan (series Item, Stock Settings, atau hash), `use_batchwise_valuation`, tanggal produksi dan kedaluwarsa. Belum: `split_batch`, qty batch per bundle, `revert_series_if_last`. |
| STK-02-017 Serial No | dikerjakan | Nomor seri unik per Item, gudang hanya lewat transaksi (`via_stock_ledger`), status pemeliharaan, field stok terkunci, cek pemakaian di SLE saat hapus, job harian `update_maintenance_status`. Belum: pemilihan nomor seri otomatis untuk transaksi keluar. |
| STK-02-013 Putaway Rule | dikerjakan | Validasi duplikat, gudang, item stok, company, kapasitas (UOM ke stock UOM) vs saldo, prioritas; `available_capacity`. Belum: `apply_putaway_rule` (dipakai Purchase Receipt/Stock Entry). |
| STK-03-005 Stock Settings | selesai | Default global, pengaturan serial/batch, kunci metode valuasi, `check_pending_reposting`, stock reservation, `do_not_use_batchwise_valuation`. |
| STK-03-001 Delivery Settings | selesai | Lampiran dispatch harus Print Format Delivery Note. |
| STK-03-003 Quick Stock Balance | selesai | Whitelist `get_stock_item_details` (permission, barcode, qty dan nilai per tanggal, gudang grup). |
| STK-04-053 item_series.py | selesai | `erp_stock_core::item_series`; golden 600 kasus vs Python (`tools/golden/item_series.py`). |
| STK-04-005 stock/utils.py | dikerjakan | `child_warehouses`, `leaf_warehouses`, `stock_value_on`, `balance_qty_on`; laporan memakai `include_uom` dan pesan reposting di `erp_stock::reports`. |
| STK-07-047 Stock Projected Qty | selesai | Script Report: filter company, gudang (subtree), item, item group, brand, `include_uom`, POS reserved (bila DocType POS Invoice terdaftar), batas company dari User Permission. |
| STK-07-043 Stock Ledger | dikerjakan | Script Report: rentang tanggal, filter item/brand/item group/gudang/voucher/project/company, User Permission gudang, baris `'Opening'` (termasuk Opening Stock pada tanggal awal), qty masuk/keluar Stock Reconciliation, `include_uom`. Belum: Inventory Dimension, filter batch dan pemecahan Serial and Batch Bundle, kolom label nomor seri/batch. |
| STK-05-014 Stock Entry (tambahan sesi ini) | dikerjakan | Repost antar gudang untuk Material Transfer (entri masuk mengikuti rate keluar, gudang tujuan dihitung ulang) dan tautan Material Request. Commit `b51232c`, `b25e0d2`. Belum: Manufacture/Repack/subkontrak/disassemble (dan repost barang jadi), serial/batch, transit, work order. |
| STK-05-009 Quality Inspection | dikerjakan | Controller lengkap dengan formula (pengganti `safe_eval`); golden 750 reading dan 1500 formula (`tools/golden/quality_inspection.py`). Commit `6be1d2c` (run 51232801368). Belum: `on_discard`, query item/inspeksi, pembuatan dari BOM, dan kewajiban inspeksi pada transaksi stok (butuh `stock_controller`). |
| STK-05-005 Material Request | dikerjakan | Validasi, status, stop/lanjut, `indented_qty` Bin, `requested_qty` Sales Order, `ordered_qty`/`per_ordered` dari Stock Entry dengan `mr_qty_allowance`. Commit `b25e0d2` (run 51233959061). Belum: Production Plan, Work Order, Job Card, Budget, `validate_with_previous_doc` Sales Order, harga dari Price List, mapper (`make_purchase_order` dkk), reorder otomatis. |
| STK-07-042 Stock Balance | dikerjakan | Script Report inti: saldo awal/masuk/keluar/akhir per item-gudang, filter company, tanggal, item, item group, brand, gudang, warehouse type, `include_uom`, baris nol. Commit `5d3517e`. Belum: Stock Closing Balance, Inventory Dimension, Adjustment Entry, reserved stock, umur stok, atribut varian, UOM alternatif. |
| STK-05-007 Pick List | dikerjakan | Lokasi dari saldo Bin dikurangi pegangan Pick List lain, cek stok bebas, `picked_qty`/`per_picked` Sales Order, `picked_qty` Material Request, `transferred_qty` dan status dari Stock Entry. Commit `844d816`, `6f7aa71`, `b1a76ab`. Belum: batch/serial, Product Bundle, Work Order, Stock Reservation, Delivery Note, pemotongan pegangan melebihi sisa pesanan, mapper. |

## Sambungan ke mesin transaksi (belum lulus CI)

| Tugas | Status | Catatan |
|---|---|---|
| STK-05-008 Purchase Receipt | dikerjakan | Nilai bawaan pihak/item dan Pricing Rule (bila Supplier ada), pajak dan diskon, `update_valuation_rate`, GL dari `purchase_receipt_gl` (persediaan, RBNB, pajak valuasi, selisih, beban pembelian), Quality Inspection wajib, repost GL. Belum: retur, barang ditolak, subkontrak, transfer internal, aset, akuntansi provisional, landed cost, serial/batch. |
| STK-05-001 Delivery Note | dikerjakan | Seperti di atas untuk penjualan, plus komisi dan tim sales; GL memakai `erp_transactions::stock_gl`. Belum: retur, transfer internal, product bundle, serial/batch. |
| STK-05-014 Stock Entry | dikerjakan | GL memakai `stock_gl`, cek tahun buku, Quality Inspection wajib. |
| STK-05-016 Stock Reconciliation | dikerjakan | GL memakai `stock_gl`, item dari customer bernilai nol. |

## Catatan untuk sesi utama

- Permintaan untuk `erp_transactions`: (1) `apply::calculate_value` belum menulis `item_wise_tax_details`, sehingga
  pajak valuasi yang dibagi per item (On Item Quantity) ditolak di Purchase Receipt; (2) `stock_gl::gl_dict` dibuat
  publik, supaya composer Purchase Receipt tidak membangun GL Entry sendiri.

- DocType `Company Restriction` (tabel anak `Item.allowed_companies`, modul Stock) ada di crate `erp_party`, sehingga
  tes `erp_stock_core` memuat JSON-nya dari `crates/erp_party/doctypes/`. Sebaiknya dipindah ke `erp_stock_core`
  (perlu `tools/gen_docs.py`/data, tidak saya ubah).
- Belum disentuh dari daftar prioritas: Serial and Batch Bundle (STK-05-011).
- `tools/golden/__pycache__/frappe_stub.cpython-313.pyc` ikut ter-commit di git (bukan dari sesi ini); sebaiknya
  dihapus dari index dan `__pycache__/` dimasukkan `.gitignore`.
