# Sesi stock

Branch `claude/stock-d33655`. Crate `erp_stock_core` dan `erp_stock`. Commit CI lulus penuh (memori dan
PostgreSQL): `b1a76ab` (run 51236529716).

**Sesudah `b1a76ab` belum lulus CI penuh.** Commit kode `d35c0d4` (run 51295894434): Format, Clippy, dan semua
tes memori lulus; tahap PostgreSQL gagal dengan `out of shared memory` / `max_locks_per_transaction` pada
`erp_accounts/tests/banking.rs` dan `erp_stock/tests/stock_entry.rs` (skema tes besar dibuat paralel). Perbaikannya
ada di `frappe_core` pada commit `6a14536` (branch `claude/trx-engine-881cf6`, CI hijau di run 51295397819), bukan di
branch ini. Karena itu semua tugas di bawah yang dikerjakan sesudah `b1a76ab` tetap `dikerjakan`.

| Tugas | Status | Catatan |
|---|---|---|
| STK-02-005 Item | dikerjakan | `erp_stock_core::item`: autoname (naming series/Item Code), validasi UOM dan faktor konversi, tipe item, naming series serial/batch, stok awal, shelf life, BOM, kode pelanggan, pajak, barcode, reorder, varian (atribut, rentang numerik, duplikat), aset tetap, sampel, default per company, kunci field setelah ada transaksi/SLE, valuasi; `on_update` menyalin nama/deskripsi/brand ke Item Price; `on_trash` menghapus Bin, Item Price, dan varian. Belum: Stock Reconciliation stok awal, Item Price otomatis dari `standard_rate`, `update_variants`, kode varian otomatis, varian manufacturer, rename/merge, checksum barcode. |
| STK-02-001 Batch | dikerjakan | `erp_stock_core::batch`: nomor batch unik per Item (tanpa beda huruf besar/kecil), penamaan (series Item, Stock Settings, atau hash), `use_batchwise_valuation`, tanggal produksi dan kedaluwarsa. Belum: `split_batch`, qty batch per bundle, `revert_series_if_last`. |
| STK-02-017 Serial No | dikerjakan | Nomor seri unik per Item, gudang hanya lewat transaksi (`via_stock_ledger`), status pemeliharaan, field stok terkunci, cek pemakaian di SLE saat hapus, job harian `update_maintenance_status`. Belum: pemilihan nomor seri otomatis untuk transaksi keluar. |
| STK-02-013 Putaway Rule | dikerjakan | Validasi duplikat, gudang, item stok, company, kapasitas, prioritas; `available_capacity`; `apply_putaway_rule` (golden 300 kasus, `tools/golden/putaway.py`); cek kapasitas di Purchase Receipt, Stock Entry, Stock Reconciliation. Belum: endpoint `apply_putaway_rule` untuk formulir. |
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
| STK-05-007 Pick List | dikerjakan | Lokasi dari saldo Bin, batch (FEFO/FIFO), atau nomor seri dikurangi pegangan lain; `picked_qty`/`per_picked` Sales Order; `picked_qty` Material Request; `transferred_qty` dan status dari Stock Entry. Belum: Product Bundle, Work Order, Stock Reservation, Delivery Note, pemotongan pegangan melebihi sisa pesanan. |

## Sambungan ke mesin transaksi (belum lulus CI)

| Tugas | Status | Catatan |
|---|---|---|
| STK-05-008 Purchase Receipt | dikerjakan | Nilai bawaan pihak/item dan Pricing Rule (bila Supplier ada), pajak dan diskon, `update_valuation_rate`, GL dari `purchase_receipt_gl` (persediaan, RBNB, pajak valuasi, selisih, beban pembelian), Quality Inspection wajib, repost GL. Belum: retur, barang ditolak, subkontrak, transfer internal, aset, akuntansi provisional, landed cost, serial/batch. |
| STK-05-001 Delivery Note | dikerjakan | Seperti di atas untuk penjualan, plus komisi dan tim sales; GL memakai `erp_transactions::stock_gl`. Belum: retur, transfer internal, product bundle, serial/batch. |
| STK-05-014 Stock Entry | dikerjakan | GL memakai `stock_gl`, cek tahun buku, Quality Inspection wajib. |
| STK-05-016 Stock Reconciliation | dikerjakan | GL memakai `stock_gl`, item dari customer bernilai nol. |

## Tambahan sesudah penggabungan main

| Tugas | Status | Catatan |
|---|---|---|
| STK-05-011 Serial and Batch Bundle | dikerjakan | `erp_stock_core::bundle`: pembuatan bundle dari baris transaksi, pemilihan batch/serial otomatis, valuasi batch (rata-rata) dan serial (rate sendiri), master Serial No dan qty Batch. Tes `erp_stock/tests/serial_batch.rs`. Belum: Stock Reconciliation untuk item batch/serial; gudang non batch-wise memakai rate gudang. |
| STK-02-002 Bin | dikerjakan | `reserved_qty` dan `ordered_qty` dari Sales Order dan Purchase Order. Belum: status Close/Hold lewat `set_value` tidak menyegarkan Bin. |
| STK-05-006 Packing Slip | dikerjakan | Validasi, `packed_qty` Delivery Note, nomor paket, berat. Tes `tests/packing_slip.rs`. |
| STK-05-004 Landed Cost Voucher | dikerjakan | Distribusi biaya (golden 400 kasus, `tools/golden/landed_cost.py`), penilaian ulang Purchase Receipt, repost, GL beban. Pesan commit `b8654f7` salah menyebut STK-05-002. Belum: Purchase Invoice/Stock Entry/subkontrak sebagai sumber, aset. |
| STK-06-002 sampai STK-06-015 | dikerjakan | `erp_stock::mappers`, 14 method whitelist (`source_name`). Sebagian diuji di `tests/packing_slip.rs`. Belum: `target_doc`, `filtered_children`, payment terms, saringan nomor seri yang diretur. STK-06-001 (antar company) belum. |
| STK-07-023, 034, 035, 036 | dikerjakan | Laporan Report Builder (`reports::lists`). |
| STK-07-004, 006, 019, 033, 048, 049, 052, 053 | dikerjakan | `reports::inventory`. Batch-Wise Balance History dan Serial No Ledger memakai Serial and Batch Entry saja (tanpa data lama di SLE dan Stock Closing). Diuji: 006, 033, 035, 048. Belum diuji: 004, 019, 023, 034, 036, 049, 052, 053. |

## Catatan untuk sesi utama

- Permintaan untuk `erp_transactions`: (1) `apply::calculate_value` belum menulis `item_wise_tax_details`, sehingga
  pajak valuasi yang dibagi per item (On Item Quantity) ditolak di Purchase Receipt; (2) `stock_gl::gl_dict` dibuat
  publik, supaya composer Purchase Receipt tidak membangun GL Entry sendiri.

- DocType `Company Restriction` (tabel anak `Item.allowed_companies`, modul Stock) ada di crate `erp_party`, sehingga
  tes `erp_stock_core` memuat JSON-nya dari `crates/erp_party/doctypes/`. Sebaiknya dipindah ke `erp_stock_core`
  (perlu `tools/gen_docs.py`/data, tidak saya ubah).
- CI PostgreSQL: mohon commit `6a14536` (`frappe_core`, skema tes bertahap) dibawa ke `main`; sesudah itu branch ini
  perlu `git merge origin/main` dan jalankan ulang CI.
