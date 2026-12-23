# Sesi stock

Branch `claude/stock-d33655`. Crate `erp_stock_core` dan `erp_stock`. Commit CI lulus (memori dan PostgreSQL):
`9b702ab` (run 51216618897).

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

## Catatan untuk sesi utama

- DocType `Company Restriction` (tabel anak `Item.allowed_companies`, modul Stock) ada di crate `erp_party`, sehingga
  tes `erp_stock_core` memuat JSON-nya dari `crates/erp_party/doctypes/`. Sebaiknya dipindah ke `erp_stock_core`
  (perlu `tools/gen_docs.py`/data, tidak saya ubah).
- Belum disentuh: Stock Balance (STK-07-042; pool valuasi, Stock Closing Entry, ageing), Serial and Batch Bundle
  (STK-05-011), repost antar gudang, Material Request, Pick List, Quality Inspection.
