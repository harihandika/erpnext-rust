# 03. Stock

**Crate Rust:** `erp_stock_core + erp_stock`  
**Folder sumber:** `erpnext/stock/`  
**Kompleksitas rewrite:** Sangat tinggi

## Fungsi

Persediaan: master Item, gudang (pohon), harga, batch dan serial, Stock Ledger Entry, Bin (saldo per gudang), penilaian persediaan (FIFO, Moving Average, LIFO), serta dokumen Material Request, Purchase Receipt, Delivery Note, Stock Entry, Stock Reconciliation, Pick List, Landed Cost Voucher, Quality Inspection, Stock Reservation, Shipment.

## Ukuran

| Metrik | Nilai |
|---|---|
| DocType | 78 (33 child table) |
| DocType submittable | 17 |
| Laporan | 54 |
| Python (non-tes) | 77,339 baris |
| Python tes | 90,883 baris |
| JS/TS/Vue | 15,540 baris |
| Endpoint API (@frappe.whitelist) | 170 |

## Alur bisnis utama

- Dokumen stok memanggil make_sl_entries(), yang memposting Stock Ledger Entry dan meng-update Bin.
- Stock Ledger Entry backdated memicu Repost Item Valuation, yang menghitung ulang valuasi setelah tanggal itu (pekerjaan latar belakang panjang).
- Perpetual inventory: dokumen stok juga memposting GL Entry lewat StockController (Stock -> Accounts).
- get_item_details() menghitung default item, harga, UOM, dan pajak untuk setiap baris transaksi.

## DocType

Tipe: **T** transaksi (submittable: Draft -> Submitted -> Cancelled), **M** master, **S** settings/single, **P** pohon.

| DocType | Tipe | Field | Baris .py | Child table | Crate |
|---|---|---|---|---|---|
| Delivery Note | T | 169 | 710 | Delivery Note Item, Item Wise Tax Detail, Packed Item, Pricing Rule Detail, Sales Taxes and Charges, Sales Team | `erp_stock` |
| Delivery Trip | T | 23 | 624 | Delivery Stop | `erp_stock` |
| Item Standard Cost | T | 9 | 494 | - | `erp_stock` |
| Landed Cost Voucher | T | 20 | 953 | Landed Cost Item, Landed Cost Purchase Receipt, Landed Cost Taxes and Charges, Landed Cost Vendor Invoice | `erp_stock` |
| Material Request | T | 40 | 836 | Material Request Item | `erp_stock` |
| Packing Slip | T | 22 | 317 | Packing Slip Item | `erp_stock` |
| Pick List | T | 35 | 2364 | Pick List Item | `erp_stock` |
| Purchase Receipt | T | 148 | 586 | Item Wise Tax Detail, Pricing Rule Detail, Purchase Receipt Item, Purchase Receipt Item Supplied, Purchase Taxes and Charges | `erp_stock` |
| Quality Inspection | T | 30 | 740 | Quality Inspection Reading | `erp_stock` |
| Repost Item Valuation | T | 33 | 1358 | - | `erp_stock_core` |
| Serial and Batch Bundle | T | 30 | 409 | Serial and Batch Entry | `erp_stock_core` |
| Shipment | T | 56 | 248 | Shipment Delivery Note, Shipment Parcel | `erp_stock` |
| Stock Closing Entry | T | 7 | 752 | - | `erp_stock_core` |
| Stock Entry | T | 88 | 2817 | Landed Cost Taxes and Charges, Stock Entry Detail | `erp_stock` |
| Stock Ledger Entry | T | 35 | 492 | - | `erp_stock_core` |
| Stock Reconciliation | T | 25 | 2094 | Stock Reconciliation Item | `erp_stock` |
| Stock Reservation Entry | T | 34 | 2501 | Serial and Batch Entry | `erp_stock` |
| Batch | M | 26 | 562 | - | `erp_stock_core` |
| Bin | M | 26 | 333 | - | `erp_stock_core` |
| Customs Tariff Number | M | 2 | 21 | - | `erp_stock_core` |
| Inventory Dimension | M | 24 | 594 | - | `erp_stock_core` |
| Item | M | 135 | 2170 | Company Restriction, Item Barcode, Item Customer Detail, Item Default, Item Reorder, Item Supplier, Item Tax, Item Variant Attribute, UOM Conversion Detail | `erp_stock_core` |
| Item Alternative | M | 6 | 139 | - | `erp_stock_core` |
| Item Attribute | M | 11 | 136 | Item Attribute Value | `erp_stock_core` |
| Item Lead Time | M | 27 | 83 | Item Lead Time Supplier | `erp_stock_core` |
| Item Manufacturer | M | 7 | 94 | - | `erp_stock_core` |
| Item Price | M | 27 | 136 | - | `erp_stock_core` |
| Manufacturer | M | 11 | 28 | - | `erp_stock_core` |
| Price List | M | 9 | 177 | Price List Country | `erp_stock_core` |
| Putaway Rule | M | 12 | 573 | - | `erp_stock_core` |
| Quality Inspection Parameter | M | 3 | 23 | - | `erp_stock_core` |
| Quality Inspection Parameter Group | M | 1 | 21 | - | `erp_stock_core` |
| Quality Inspection Template | M | 2 | 90 | Item Quality Inspection Parameter | `erp_stock_core` |
| Serial No | M | 36 | 327 | - | `erp_stock_core` |
| Shipment Parcel Template | M | 5 | 32 | - | `erp_stock_core` |
| Stock Closing Balance | M | 25 | 36 | - | `erp_stock_core` |
| Stock Entry Type | M | 4 | 382 | - | `erp_stock_core` |
| UOM Category | M | 1 | 20 | - | `erp_stock_core` |
| Warehouse | M P | 35 | 460 | - | `erp_stock_core` |
| Warehouse Type | M | 1 | 26 | - | `erp_stock_core` |
| Delivery Settings | S | 6 | 36 | - | `erp_stock` |
| Item Variant Settings | S | 6 | 75 | Variant Field | `erp_stock` |
| Quick Stock Balance | S | 12 | 102 | - | `erp_stock` |
| Stock Reposting Settings | S | 17 | 122 | - | `erp_stock` |
| Stock Settings | S | 81 | 400 | - | `erp_stock_core` |

Child table tanpa induk di modul mana pun (mungkin dipakai lewat kode atau sudah usang): Item Variant, Item Website Specification.

## Laporan

- **Query Report** (2): Material Requests for which Supplier Quotations are not created, Requested Items To Be Transferred
- **Report Builder** (4): Item-wise Price List Rate, Serial No Service Contract Expiry, Serial No Status, Serial No Warranty Expiry
- **Script Report** (48): Available Batch Report, Available Serial No, BOM Search, Batch Item Expiry Status, Batch Split Tree, Batch-Wise Balance History, COGS By Item Group, Delayed Item Report, Delayed Order Report, Delivery Note Trends, FIFO Queue vs Qty After Transaction Comparison, Incorrect Balance Qty After Transaction, Incorrect Serial No Valuation, Incorrect Serial and Batch Bundle, Incorrect Stock Value Report, Item Balance (Simple), Item Price Stock, Item Prices, Item Shortage Report, Item Variant Details, Item Where Used, Item Wise Consumption, Items To Be Requested, Itemwise Recommended Reorder Level, Landed Cost Report, Negative Batch Report, Product Bundle Balance, Purchase Receipt Trends, Reserved Stock, Serial No Ledger, Serial No and Batch Traceability, Serial and Batch Summary, Serial and Batch Wise Stock Balance, Stock Ageing, Stock Analytics, Stock Balance, Stock Ledger, Stock Ledger Entries of Cancelled Vouchers, Stock Ledger Invariant Check, Stock Ledger Variance, Stock Projected Qty, Stock Qty vs Batch Qty, Stock Qty vs Serial No Count, Stock Valuation Comparison, Stock and Account Value Comparison, Total Stock Summary, Warehouse Wise Stock Balance, Warehouse wise Item Balance Age and Value

## Ketergantungan

- **Import Python ke modul lain** (jumlah baris import): accounts (79), controllers (51), manufacturing (29), setup (17), selling (14), buying (7), utilities (6), assets (4), deprecation_dumpster (4), subcontracting (3), projects (2), exceptions (2)
- **Field Link/Table ke DocType modul lain**: Setup (76), frappe/core (47), Accounts (41), Selling (17), Buying (14), Manufacturing (13), Projects (10), Assets (8), Subcontracting (4)
- **Dependensi crate yang diusulkan**: erp_accounts_core, erp_party, erp_setup, erp_stock_core, erp_transactions, frappe_core

## File inti yang harus dipelajari

- `erpnext/stock/stock_ledger.py`
- `erpnext/stock/valuation.py`
- `erpnext/stock/services/serial_batch_bundle_service.py`
- `erpnext/stock/services/stock_ledger_service.py`
- `erpnext/stock/services/base_stock_gl_composer.py`
- `erpnext/stock/get_item_details.py`
- `erpnext/stock/utils.py`
- `erpnext/controllers/stock_controller.py`
- `erpnext/stock/doctype/stock_entry/stock_entry.py`

Controller DocType terbesar: Stock Entry (2817 baris), Stock Reservation Entry (2501 baris), Pick List (2364 baris), Item (2170 baris), Stock Reconciliation (2094 baris), Repost Item Valuation (1358 baris), Packed Item (983 baris), Landed Cost Voucher (953 baris).

## Catatan untuk rewrite Rust

- stock_ledger.py (3.144 baris) adalah inti tersulit: valuasi berantai, reposting, dan locking Bin. Port pertama kali dengan golden test dari tes Python.
- Antrian valuasi FIFO/LIFO disimpan sebagai JSON di setiap SLE. Pertahankan format itu bila Rust dan Python berbagi database.
- Stock Entry punya banyak 'purpose' yang milik Manufacturing (Manufacture, Material Transfer for Manufacture). Di Rust, buat trait/hook supaya erp_stock tidak bergantung pada erp_manufacturing.
- Konkurensi: update Bin dan SLE harus serial per (item, warehouse). Rencanakan locking baris atau antrian per kunci.
