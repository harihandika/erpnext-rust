# M03. Stock

Analisis modul: [../modules/03-stock.md](../modules/03-stock.md).  
Crate: `erp_setup` (fase 1), `erp_stock_core` (fase 1), `erp_party` (fase 2), `erp_transactions` (fase 2), `erp_accounts` (fase 3), `erp_buying` (fase 3), `erp_selling` (fase 3), `erp_stock` (fase 3), `erp_manufacturing` (fase 4).  
Butuh crate lain selesai lebih dulu: `frappe_core`, `erp_accounts_core`, `erp_crm`.

**Jumlah tugas:** 294  
**Selesai:** 23 tugas, 51 dari 1012 poin  
**Total poin relatif:** 1012  
**Sebaran ukuran:** S 146, M 102, L 30, XL 16

| Paket | Nama | Tugas | Poin |
|---|---|---|---|
| STK-01 | Model dan skema | 4 | 18 |
| STK-02 | Master data | 23 | 84 |
| STK-03 | Settings | 5 | 7 |
| STK-04 | Logika inti (engine) | 66 | 269 |
| STK-05 | Dokumen transaksi | 17 | 246 |
| STK-06 | Pemetaan antar dokumen | 15 | 15 |
| STK-07 | Laporan | 54 | 176 |
| STK-08 | Job terjadwal dan event | 7 | 7 |
| STK-09 | Endpoint API | 57 | 65 |
| STK-10 | UI (bergantung keputusan frontend) | 45 | 117 |
| STK-11 | Uji integrasi dan penerimaan modul | 1 | 8 |

## STK-01 Model dan skema

**Kriteria selesai:** Struct Rust dibangkitkan dari JSON DocType (termasuk child table); tabel kompatibel dengan skema `tab<DocType>`; round-trip baca/tulis lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| STK-01-001 | selesai | Model 40 DocType (12 child table) untuk `erp_stock_core` | L | 1 | `erp_stock_core` | FRM-02-002, FRM-03-002 | 40 DocType dibangkitkan di erp_stock_core; round-trip tests/models.rs (memory+PG). |
| STK-01-002 | selesai | Model 1 DocType (1 child table) untuk `erp_setup` | S | 1 | `erp_setup` | FRM-02-002, FRM-03-002 | Struct dibangkitkan di crates/erp_setup/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| STK-01-003 | selesai | Model 1 DocType (1 child table) untuk `erp_party` | S | 2 | `erp_party` | FRM-02-002, FRM-03-002 | Struct dibangkitkan di crates/erp_party/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| STK-01-004 | selesai | Model 36 DocType (19 child table) untuk `erp_stock` | L | 3 | `erp_stock` | FRM-02-002, FRM-03-002 | Struct dibangkitkan di crates/erp_stock/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |

## STK-02 Master data

**Kriteria selesai:** Validasi, naming, default, dan permission sama dengan Python; hook controller diport; tes Python DocType ini diport dan lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| STK-02-001 | dikerjakan | Master: Batch | L | 1 | `erp_stock_core` | STK-01-001, FRM-04-002 | 23 Des 2026 (sesi stock): `erp_stock_core::batch`: nomor batch unik per Item (tanpa beda huruf besar/kecil), penamaan (series Item, Stock Settings, atau hash... |
| STK-02-002 | dikerjakan | Master: Bin | M | 1 | `erp_stock_core` | STK-01-001, FRM-04-002 | Bin: get_or_make_bin, projected_qty, saldo dari ledger. Belum: reserved qty dari order/produksi/subkontrak. |
| STK-02-003 | selesai | Master: Customs Tariff Number | S | 1 | `erp_stock_core` | STK-01-001, FRM-04-002 | Tanpa logika di Python; CRUD diuji: masters.rs, tests/masters.rs (memory+PG). |
| STK-02-004 | - | Master: Inventory Dimension | L | 1 | `erp_stock_core` | STK-01-001, FRM-04-002 | 594 baris controller, 1295 baris tes |
| STK-02-005 | dikerjakan | Master: Item | XL | 1 | `erp_stock_core` | STK-01-001, FRM-04-002 | 23 Des 2026 (sesi stock): `erp_stock_core::item`: autoname (naming series/Item Code), validasi UOM dan faktor konversi, tipe item, naming series serial/batch... |
| STK-02-006 | selesai | Master: Item Alternative | M | 1 | `erp_stock_core` | STK-01-001, FRM-04-002 | Validasi Item Alternative: masters.rs, tests/masters.rs (memory+PG). |
| STK-02-007 | dikerjakan | Master: Item Attribute | M | 1 | `erp_stock_core` | STK-01-001, FRM-04-002 | Validasi numeric/duplikat, propagasi disabled: masters.rs, tests/masters.rs (memory+PG). Belum: dampak ke item varian. |
| STK-02-008 | selesai | Master: Item Lead Time | S | 1 | `erp_stock_core` | STK-01-001, FRM-04-002 | Kapasitas per hari dan supplier: masters.rs, tests/masters.rs (memory+PG). |
| STK-02-009 | selesai | Master: Item Manufacturer | S | 1 | `erp_stock_core` | STK-01-001, FRM-04-002 | Duplikat dan default manufacturer di Item: masters.rs, tests/masters.rs (memory+PG). |
| STK-02-010 | selesai | Master: Item Price | M | 1 | `erp_stock_core` | STK-01-001, FRM-04-002 | Validasi, detail price list/item, duplikat: masters.rs, tests/masters.rs (memory+PG). |
| STK-02-011 | dikerjakan | Master: Manufacturer | S | 1 | `erp_stock_core` | STK-01-001, FRM-04-002 | CRUD diuji: masters.rs, tests/masters.rs (memory+PG). Belum: onload address/contact. |
| STK-02-012 | selesai | Master: Price List | M | 1 | `erp_stock_core` | STK-01-001, FRM-04-002 | Validasi, default di Settings (bila ada), sinkron Item Price: masters.rs, tests/masters.rs (memory+PG). |
| STK-02-013 | dikerjakan | Master: Putaway Rule | L | 1 | `erp_stock_core` | STK-01-001, FRM-04-002 | 23 Des 2026 (sesi stock): Validasi duplikat, gudang, item stok, company, kapasitas (UOM ke stock UOM) vs saldo, prioritas; `available_capacity`. Belum: `appl... |
| STK-02-014 | selesai | Master: Quality Inspection Parameter | S | 1 | `erp_stock_core` | STK-01-001, FRM-04-002 | Tanpa logika di Python; CRUD diuji: masters.rs, tests/masters.rs (memory+PG). |
| STK-02-015 | selesai | Master: Quality Inspection Parameter Group | S | 1 | `erp_stock_core` | STK-01-001, FRM-04-002 | Tanpa logika di Python; CRUD diuji: masters.rs, tests/masters.rs (memory+PG). |
| STK-02-016 | selesai | Master: Quality Inspection Template | S | 1 | `erp_stock_core` | STK-01-001, FRM-04-002 | Parameter ganda dan kriteria: masters.rs, tests/masters.rs (memory+PG). |
| STK-02-017 | dikerjakan | Master: Serial No | M | 1 | `erp_stock_core` | STK-01-001, FRM-04-002 | 23 Des 2026 (sesi stock): Nomor seri unik per Item, gudang hanya lewat transaksi (`via_stock_ledger`), status pemeliharaan, field stok terkunci, cek pemakaia... |
| STK-02-018 | selesai | Master: Shipment Parcel Template | S | 1 | `erp_stock_core` | STK-01-001, FRM-04-002 | Dimensi harus > 0: masters.rs, tests/masters.rs (memory+PG). |
| STK-02-019 | selesai | Master: Stock Closing Balance | S | 1 | `erp_stock_core` | STK-01-001, FRM-04-002 | Tanpa logika di Python; penamaan, field wajib, baca, hapus diuji: crates/erp_stock_core/tests/plain.rs (memory+PG). |
| STK-02-020 | dikerjakan | Master: Stock Entry Type | M | 1 | `erp_stock_core` | STK-01-001, FRM-04-002 | Validasi Stock Entry Type: masters.rs, tests/masters.rs (memory+PG). Belum: ManufactureEntry (bersama Stock Entry). |
| STK-02-021 | selesai | Master: UOM Category | S | 1 | `erp_stock_core` | STK-01-001, FRM-04-002 | Tanpa logika di Python; CRUD diuji: masters.rs, tests/masters.rs (memory+PG). |
| STK-02-022 | dikerjakan | Master (pohon): Warehouse | L | 1 | `erp_stock_core` | STK-01-001, FRM-04-002, FRM-03-005 | Warehouse: autoname, pohon, larangan hapus bila ada stok/ledger/anak. Belum: konversi grup/ledger, akun inventory, onload address. |
| STK-02-023 | selesai | Master: Warehouse Type | S | 1 | `erp_stock_core` | STK-01-001, FRM-04-002 | Larangan hapus Transit: masters.rs, tests/masters.rs (memory+PG). |

## STK-03 Settings

**Kriteria selesai:** Nilai default dan validasi sama dengan Python; dibaca lewat API settings `frappe_core`.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| STK-03-001 | selesai | Settings: Delivery Settings | S | 3 | `erp_stock` | STK-01-004, FRM-04-002 | 23 Des 2026 (sesi stock): Lampiran dispatch harus Print Format Delivery Note. |
| STK-03-002 | dikerjakan | Settings: Item Variant Settings | S | 3 | `erp_stock` | STK-01-004, FRM-04-002 | Validasi: crates/erp_stock/src/settings.rs, tests/settings.rs (memory+PG). Belum: pengisian daftar field bawaan varian. |
| STK-03-003 | selesai | Settings: Quick Stock Balance | S | 3 | `erp_stock` | STK-01-004, FRM-04-002 | 23 Des 2026 (sesi stock): Whitelist `get_stock_item_details` (permission, barcode, qty dan nilai per tanggal, gudang grup). |
| STK-03-004 | dikerjakan | Settings: Stock Reposting Settings | S | 3 | `erp_stock` | STK-01-004, FRM-04-002 | Validasi: crates/erp_stock/src/settings.rs, tests/settings.rs (memory+PG). Belum: konversi ke reposting per item-gudang. |
| STK-03-005 | selesai | Settings: Stock Settings | M | 1 | `erp_stock_core` | STK-01-001, FRM-04-002 | Validasi Stock Settings: settings.rs, tests/ledger.rs (memory+PG). Belum: naming series Item, property setter, cek repost/reservasi. 23 Des 2026 (sesi stock)... |

## STK-04 Logika inti (engine)

**Kriteria selesai:** Fungsi publik diport dengan unit test; untuk perhitungan uang/stok ada golden test yang dibandingkan dengan output Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| STK-04-001 | dikerjakan | Port `stock/stock_ledger.py` | XL | 1 | `erp_stock_core` | STK-01-001 | balance.rs (process_sle tanpa serial/batch, identik Python pada 327.183 pergerakan acak) dan ledger.rs (make_sl_entries, batal, entri mundur, stok negatif, B... |
| STK-04-002 | - | Port `stock/doctype/stock_entry/services/manufacturing.py` | XL | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 2246 baris Python |
| STK-04-003 | - | Port `stock/expected_valuation.py` | L | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 1095 baris Python |
| STK-04-004 | - | Port `stock/valuation_adjustment.py` | L | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 1026 baris Python |
| STK-04-005 | dikerjakan | Port `stock/utils.py` | L | 1 | `erp_stock_core` | STK-01-001 | 23 Des 2026 (sesi stock): `child_warehouses`, `leaf_warehouses`, `stock_value_on`, `balance_qty_on`; laporan memakai `include_uom` dan pesan reposting di `er... |
| STK-04-006 | - | Port `stock/doctype/stock_entry/services/disassemble.py` | L | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 883 baris Python |
| STK-04-007 | - | Port `stock/doctype/stock_entry/services/material_transfer.py` | L | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 833 baris Python |
| STK-04-008 | - | Port `stock/doctype/delivery_note/services/billing_status.py` | L | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 809 baris Python |
| STK-04-009 | - | Port `stock/doctype/delivery_note/mapper.py` | L | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 775 baris Python |
| STK-04-010 | - | Port `stock/doctype/purchase_receipt/services/billing_status.py` | L | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 756 baris Python |
| STK-04-011 | - | Port `stock/doctype/stock_entry/services/serial_batch.py` | L | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 742 baris Python |
| STK-04-012 | - | Port `stock/doctype/pick_list/mapper.py` | L | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 698 baris Python |
| STK-04-013 | - | Port `stock/services/serial_batch_bundle_service.py` | L | 1 | `erp_stock_core` | STK-01-001 | 628 baris Python |
| STK-04-014 | - | Port `stock/serial_batch_bundle/legacy_valuation.py` | M | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 562 baris Python |
| STK-04-015 | - | Port `stock/doctype/material_request/mapper.py` | M | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 559 baris Python |
| STK-04-016 | - | Port `stock/doctype/serial_and_batch_bundle/services/validation.py` | M | 1 | `erp_stock_core` | STK-01-001 | 553 baris Python |
| STK-04-017 | - | Port `stock/serial_batch_bundle/ledger_posting.py` | M | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 542 baris Python |
| STK-04-018 | - | Port `stock/doctype/serial_and_batch_bundle/services/returns.py` | M | 1 | `erp_stock_core` | STK-01-001 | 534 baris Python |
| STK-04-019 | - | Port `stock/doctype/purchase_receipt/services/gl_composer.py` | M | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 518 baris Python |
| STK-04-020 | - | Port `stock/page/valuation_rate_breakdown/valuation_rate_breakdown.py` | M | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 502 baris Python |
| STK-04-021 | - | Port `stock/page/valuation_rate_breakdown/serial_batch.py` | M | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 489 baris Python |
| STK-04-022 | - | Port `stock/serial_batch_bundle/availability/reservations.py` | M | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 476 baris Python |
| STK-04-023 | - | Port `stock/serial_batch_bundle/creation.py` | M | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 447 baris Python |
| STK-04-024 | - | Port `stock/serial_batch_bundle/availability/batches.py` | M | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 441 baris Python |
| STK-04-025 | - | Port `stock/reorder_item.py` | M | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 431 baris Python |
| STK-04-026 | - | Port `stock/services/serial_batch_validation_service.py` | M | 1 | `erp_stock_core` | STK-01-001 | 407 baris Python |
| STK-04-027 | - | Port `stock/serial_batch_bundle/valuation.py` | M | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 405 baris Python |
| STK-04-028 | - | Port `stock/doctype/stock_entry/services/subcontracting.py` | M | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 404 baris Python |
| STK-04-029 | - | Port `stock/serial_batch_bundle/availability/serial_nos.py` | M | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 398 baris Python |
| STK-04-030 | - | Port `stock/doctype/serial_and_batch_bundle/inline_editor.py` | M | 1 | `erp_stock_core` | STK-01-001 | 374 baris Python |
| STK-04-031 | - | Port `stock/doctype/purchase_receipt/services/provisional_accounting.py` | M | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 372 baris Python |
| STK-04-032 | - | Port `stock/doctype/serial_and_batch_bundle/api.py` | M | 1 | `erp_stock_core` | STK-01-001 | 370 baris Python |
| STK-04-033 | - | Port `stock/stock_balance.py` | M | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 363 baris Python |
| STK-04-034 | - | Port `stock/serial_batch_bundle/bundle_entries.py` | M | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 363 baris Python |
| STK-04-035 | - | Port `stock/doctype/serial_and_batch_bundle/services/valuation.py` | M | 1 | `erp_stock_core` | STK-01-001 | 362 baris Python |
| STK-04-036 | - | Port `stock/page/valuation_rate_breakdown/backdated.py` | M | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 345 baris Python |
| STK-04-037 | - | Port `stock/services/base_stock_gl_composer.py` | M | 1 | `erp_stock_core` | STK-01-001 | 327 baris Python |
| STK-04-038 | - | Port `stock/doctype/stock_entry/services/gl_composer.py` | M | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 306 baris Python |
| STK-04-039 | - | Port `stock/doctype/serial_and_batch_bundle/services/voucher_link.py` | M | 1 | `erp_stock_core` | STK-01-001 | 296 baris Python |
| STK-04-040 | - | Port `stock/doctype/purchase_receipt/mapper.py` | M | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 291 baris Python |
| STK-04-041 | - | Port `stock/doctype/item/item_search.py` | M | 1 | `erp_stock_core` | STK-01-001 | 285 baris Python |
| STK-04-042 | selesai | Port `stock/valuation.py` | M | 1 | `erp_stock_core` | STK-01-001 | erp_stock_core/src/valuation.rs (FIFO/LIFO, f64); 281.079 operasi acak identik bit-per-bit dengan Python, 400 kasus di-commit. |
| STK-04-043 | - | Port `stock/doctype/serial_and_batch_bundle/services/batch_stock.py` | M | 1 | `erp_stock_core` | STK-01-001 | 280 baris Python |
| STK-04-044 | - | Port `stock/services/stock_ledger_service.py` | M | 1 | `erp_stock_core` | STK-01-001 | 260 baris Python |
| STK-04-045 | - | Port `stock/doctype/serial_and_batch_bundle/services/future_transactions.py` | M | 1 | `erp_stock_core` | STK-01-001 | 251 baris Python |
| STK-04-046 | - | Port `stock/doctype/stock_entry/services/carried_cost.py` | M | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 250 baris Python |
| STK-04-047 | - | Port `stock/services/internal_transfer.py` | M | 1 | `erp_stock_core` | STK-01-001 | 242 baris Python |
| STK-04-048 | - | Port `stock/doctype/stock_entry/services/batch_split.py` | M | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 241 baris Python |
| STK-04-049 | - | Port `stock/serial_batch_identity.py` | M | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 212 baris Python |
| STK-04-050 | - | Port `stock/services/quality_inspection_service.py` | M | 1 | `erp_stock_core` | STK-01-001 | 210 baris Python |
| STK-04-051 | - | Port `stock/doctype/stock_entry/stock_entry_utils.py` | M | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 209 baris Python |
| STK-04-052 | - | Port `stock/page/valuation_rate_breakdown/ledger_checks.py` | M | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 177 baris Python |
| STK-04-053 | selesai | Port `stock/doctype/item/item_series.py` | M | 1 | `erp_stock_core` | STK-01-001 | 23 Des 2026 (sesi stock): `erp_stock_core::item_series`; golden 600 kasus vs Python (`tools/golden/item_series.py`). |
| STK-04-054 | - | Port `stock/stock_ledger_audit.py` | M | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 167 baris Python |
| STK-04-055 | - | Port `stock/page/valuation_rate_breakdown/legacy.py` | M | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 163 baris Python |
| STK-04-056 | - | Port `stock/dashboard/item_dashboard.py` | M | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 154 baris Python |
| STK-04-057 | - | Port `stock/serial_batch_bundle/batch_qty.py` | S | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 146 baris Python |
| STK-04-058 | - | Port `stock/serial_batch_bundle/serial_no_status.py` | S | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 144 baris Python |
| STK-04-059 | - | Port `stock/dashboard/warehouse_capacity_dashboard.py` | S | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 130 baris Python |
| STK-04-060 | - | Port `stock/doctype/stock_entry/services/stock_entry_base.py` | S | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 127 baris Python |
| STK-04-061 | - | Port `stock/doctype/serial_and_batch_bundle/csv_import.py` | S | 1 | `erp_stock_core` | STK-01-001 | 101 baris Python |
| STK-04-062 | - | Port `stock/dashboard_chart_source/stock_value_by_item_group/stock_value_by_item_group.py` | S | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 92 baris Python |
| STK-04-063 | - | Port `stock/services/return_charges.py` | S | 1 | `erp_stock_core` | STK-01-001 | 88 baris Python |
| STK-04-064 | - | Port `stock/doctype/stock_entry/services/material_receipt_issue.py` | S | 3 | `erp_stock` | STK-01-004, TRX-04-001 | 87 baris Python |
| STK-04-065 | - | Port 5 file utilitas kecil | S | 1 | `erp_stock_core` | STK-01-001 | 141 baris Python |
| STK-04-066 | - | Port 11 file utilitas kecil | M | 3 | `erp_stock` | STK-01-004 | 381 baris Python |

## STK-05 Dokumen transaksi

**Kriteria selesai:** Siklus Draft -> Submit -> Cancel -> Amend berjalan; posting GL/stok (bila ada) identik dengan Python pada data uji (differential test); status dokumen sumber ikut ter-update; tes Python diport dan lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| STK-05-001 | dikerjakan | Transaksi: Delivery Note | XL | 3 | `erp_stock` | STK-01-004, FRM-04-002, STK-04-002, STK-04-003, TRX-04-005 | erp_stock::trade: pengiriman tanpa pajak/diskon/retur, Stock Ledger, GL persediaan vs beban, repost akibat entri mundur, cancel; erp_accounts/tests/buy_sell_... |
| STK-05-002 | - | Transaksi: Delivery Trip | L | 3 | `erp_stock` | STK-01-004, FRM-04-002, STK-04-002, STK-04-003 | 624 baris controller, 603 baris tes; child: Delivery Stop |
| STK-05-003 | - | Transaksi: Item Standard Cost | L | 3 | `erp_stock` | STK-01-004, FRM-04-002, STK-04-002, STK-04-003 | 494 baris controller, 1450 baris tes |
| STK-05-004 | - | Transaksi: Landed Cost Voucher | XL | 3 | `erp_stock` | STK-01-004, FRM-04-002, STK-04-002, STK-04-003, TRX-04-005 | 953 baris controller, 2292 baris tes; posting GL, posting stok; child: Landed Cost Item, Landed Cost Purchase Receipt, Landed Cost Taxes and Charges, Landed ... |
| STK-05-005 | dikerjakan | Transaksi: Material Request | XL | 3 | `erp_stock` | STK-01-004, FRM-04-002, STK-04-002, STK-04-003 | 23 Des 2026 (sesi stock): Validasi, status, stop/lanjut, `indented_qty` Bin, `requested_qty` Sales Order, `ordered_qty`/`per_ordered` dari Stock Entry dengan... |
| STK-05-006 | - | Transaksi: Packing Slip | M | 3 | `erp_stock` | STK-01-004, FRM-04-002, STK-04-002, STK-04-003 | 317 baris controller, 273 baris tes; update status dokumen sumber; child: Packing Slip Item |
| STK-05-007 | dikerjakan | Transaksi: Pick List | XL | 3 | `erp_stock` | STK-01-004, FRM-04-002, STK-04-002, STK-04-003 | 23 Des 2026 (sesi stock): Lokasi dari saldo Bin dikurangi pegangan Pick List lain, cek stok bebas, `picked_qty`/`per_picked` Sales Order, `picked_qty` Materi... |
| STK-05-008 | dikerjakan | Transaksi: Purchase Receipt | XL | 3 | `erp_stock` | STK-01-004, FRM-04-002, STK-04-002, STK-04-003, TRX-04-005 | erp_stock::trade: penerimaan barang tanpa pajak/diskon/retur, Stock Ledger, GL persediaan vs Stock Received But Not Billed, cancel; erp_accounts/tests/buy_se... |
| STK-05-009 | dikerjakan | Transaksi: Quality Inspection | L | 3 | `erp_stock` | STK-01-004, FRM-04-002, STK-04-002, STK-04-003 | 23 Des 2026 (sesi stock): Controller lengkap dengan formula (pengganti `safe_eval`); golden 750 reading dan 1500 formula (`tools/golden/quality_inspection.py... |
| STK-05-010 | - | Transaksi: Repost Item Valuation | XL | 1 | `erp_stock_core` | STK-01-001, FRM-04-002, STK-04-001, STK-04-005 | 1358 baris controller, 1771 baris tes; posting stok |
| STK-05-011 | - | Transaksi: Serial and Batch Bundle | XL | 1 | `erp_stock_core` | STK-01-001, FRM-04-002, STK-04-001, STK-04-005 | 409 baris controller, 5026 baris tes; child: Serial and Batch Entry |
| STK-05-012 | - | Transaksi: Shipment | M | 3 | `erp_stock` | STK-01-004, FRM-04-002, STK-04-002, STK-04-003 | 248 baris controller, 384 baris tes; child: Shipment Delivery Note, Shipment Parcel |
| STK-05-013 | - | Transaksi: Stock Closing Entry | L | 1 | `erp_stock_core` | STK-01-001, FRM-04-002, STK-04-001, STK-04-005 | 752 baris controller, 776 baris tes |
| STK-05-014 | dikerjakan | Transaksi: Stock Entry | XL | 3 | `erp_stock` | STK-01-004, FRM-04-002, STK-04-002, STK-04-003, TRX-04-005 | erp_stock::stock_entry: Material Receipt/Issue/Transfer, posting Stock Ledger + Bin + GL perpetual inventory, cancel; tests/stock_entry.rs (memory+PG). Belum... |
| STK-05-015 | dikerjakan | Transaksi: Stock Ledger Entry | L | 1 | `erp_stock_core` | STK-01-001, FRM-04-002, STK-04-001, STK-04-005 | Controller SLE: wajib, gudang, tahun buku, pembekuan; tests/ledger.rs. Belum: batch kedaluwarsa, dimensi, role transaksi mundur, serial/batch bundle. |
| STK-05-016 | dikerjakan | Transaksi: Stock Reconciliation | XL | 3 | `erp_stock` | STK-01-004, FRM-04-002, STK-04-002, STK-04-003, TRX-04-005 | erp_stock::stock_reconciliation: stok awal dan penyesuaian non serial/batch, GL, cancel; tests/reconciliation.rs (memory+PG). Belum: serial/batch, Adjustment... |
| STK-05-017 | - | Transaksi: Stock Reservation Entry | XL | 3 | `erp_stock` | STK-01-004, FRM-04-002, STK-04-002, STK-04-003 | 2501 baris controller, 3353 baris tes; child: Serial and Batch Entry |

## STK-06 Pemetaan antar dokumen

**Kriteria selesai:** Pemetaan berbasis metadata (dokumen generik), tanpa dependensi crate ke modul sumber; hasil sama dengan `get_mapped_doc` Python untuk data uji.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| STK-06-001 | - | `make_inter_company_transaction`: ? -> ? | S | 3 | `erp_stock` | FRM-04-002 | Crate ditentukan oleh DocType tujuan; DocType tujuan tidak terbaca otomatis, cek kodenya |
| STK-06-002 | - | `make_quality_inspection`: BOM -> Quality Inspection | S | 4 | `erp_manufacturing` | FRM-04-002, MFG-05-001, STK-05-009 | Crate ditentukan oleh DocType tujuan |
| STK-06-003 | - | `make_delivery_trip`: Delivery Note -> Delivery Stop | S | 3 | `erp_stock` | FRM-04-002, STK-05-001 | Crate ditentukan oleh DocType tujuan |
| STK-06-004 | - | `make_installation_note`: Delivery Note -> Installation Note | S | 3 | `erp_selling` | FRM-04-002, STK-05-001, SEL-05-001 | Crate ditentukan oleh DocType tujuan |
| STK-06-005 | - | `make_packing_slip`: Delivery Note -> Packing Slip | S | 3 | `erp_stock` | FRM-04-002, STK-05-001, STK-05-006 | Crate ditentukan oleh DocType tujuan |
| STK-06-006 | - | `make_sales_invoice`: Delivery Note -> Sales Invoice | S | 3 | `erp_accounts` | FRM-04-002, STK-05-001, ACC-05-029 | Crate ditentukan oleh DocType tujuan |
| STK-06-007 | - | `make_shipment`: Delivery Note -> Shipment | S | 3 | `erp_stock` | FRM-04-002, STK-05-001, STK-05-012 | Crate ditentukan oleh DocType tujuan |
| STK-06-008 | - | `create_pick_list`: Material Request -> Pick List | S | 3 | `erp_stock` | FRM-04-002, STK-05-005, STK-05-007 | Crate ditentukan oleh DocType tujuan |
| STK-06-009 | - | `make_purchase_order`: Material Request -> Purchase Order | S | 3 | `erp_buying` | FRM-04-002, STK-05-005, BUY-05-001 | Crate ditentukan oleh DocType tujuan |
| STK-06-010 | - | `make_request_for_quotation`: Material Request -> Request for Quotation | S | 3 | `erp_buying` | FRM-04-002, STK-05-005, BUY-05-002 | Crate ditentukan oleh DocType tujuan |
| STK-06-011 | - | `make_stock_entry`: Material Request -> Stock Entry | S | 3 | `erp_stock` | FRM-04-002, STK-05-005, STK-05-014 | Crate ditentukan oleh DocType tujuan |
| STK-06-012 | - | `make_supplier_quotation`: Material Request -> Supplier Quotation | S | 3 | `erp_buying` | FRM-04-002, STK-05-005, BUY-05-003 | Crate ditentukan oleh DocType tujuan |
| STK-06-013 | - | `make_purchase_invoice`: Purchase Receipt -> Purchase Invoice | S | 3 | `erp_accounts` | FRM-04-002, STK-05-008, ACC-05-026 | Crate ditentukan oleh DocType tujuan |
| STK-06-014 | - | `make_stock_entry`: Purchase Receipt -> Stock Entry | S | 3 | `erp_stock` | FRM-04-002, STK-05-008, STK-05-014 | Crate ditentukan oleh DocType tujuan |
| STK-06-015 | - | `make_stock_in_entry`: Stock Entry -> Stock Entry | S | 3 | `erp_stock` | FRM-04-002, STK-05-014 | Crate ditentukan oleh DocType tujuan |

## STK-07 Laporan

**Kriteria selesai:** Filter, kolom, dan total sama dengan laporan Python pada data uji yang sama.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| STK-07-001 | - | Laporan (Script Report): Available Batch Report | M | 3 | `erp_stock` | FRM-08-001, STK-05-015 | 202 baris Python, 93 baris JS filter; DocType acuan: Stock Ledger Entry |
| STK-07-002 | - | Laporan (Script Report): Available Serial No | M | 3 | `erp_stock` | FRM-08-001, STK-05-015 | 292 baris Python, 81 baris JS filter; DocType acuan: Stock Ledger Entry |
| STK-07-003 | - | Laporan (Script Report): BOM Search | S | 4 | `erp_manufacturing` | FRM-08-001, MFG-05-001 | 64 baris Python, 42 baris JS filter; DocType acuan: BOM |
| STK-07-004 | - | Laporan (Script Report): Batch Item Expiry Status | M | 3 | `erp_stock` | FRM-08-001, STK-05-015 | 144 baris Python, 37 baris JS filter; DocType acuan: Stock Ledger Entry |
| STK-07-005 | - | Laporan (Script Report): Batch Split Tree | M | 3 | `erp_stock` | FRM-08-001, STK-02-001 | 194 baris Python, 22 baris JS filter; DocType acuan: Batch |
| STK-07-006 | - | Laporan (Script Report): Batch-Wise Balance History | M | 3 | `erp_stock` | FRM-08-001, STK-05-015 | 385 baris Python, 92 baris JS filter; DocType acuan: Stock Ledger Entry |
| STK-07-007 | - | Laporan (Script Report): COGS By Item Group | M | 3 | `erp_stock` | FRM-08-001, ACC-05-010 | 236 baris Python, 29 baris JS filter; DocType acuan: GL Entry |
| STK-07-008 | - | Laporan (Script Report): Delayed Item Report | M | 3 | `erp_stock` | FRM-08-001, STK-05-001 | 182 baris Python, 61 baris JS filter; DocType acuan: Delivery Note |
| STK-07-009 | - | Laporan (Script Report): Delayed Order Report | S | 3 | `erp_stock` | FRM-08-001, STK-05-001 | 99 baris Python, 61 baris JS filter; DocType acuan: Delivery Note |
| STK-07-010 | - | Laporan (Script Report): Delivery Note Trends | S | 3 | `erp_stock` | FRM-08-001, STK-05-001 | 57 baris Python, 4 baris JS filter; DocType acuan: Delivery Note |
| STK-07-011 | - | Laporan (Script Report): FIFO Queue vs Qty After Transaction Comparison | M | 3 | `erp_stock` | FRM-08-001, STK-05-015 | 258 baris Python, 61 baris JS filter; DocType acuan: Stock Ledger Entry |
| STK-07-012 | - | Laporan (Script Report): Incorrect Balance Qty After Transaction | M | 3 | `erp_stock` | FRM-08-001, STK-05-015 | 161 baris Python, 31 baris JS filter; DocType acuan: Stock Ledger Entry |
| STK-07-013 | - | Laporan (Script Report): Incorrect Serial No Valuation | M | 3 | `erp_stock` | FRM-08-001, STK-05-015 | 221 baris Python, 42 baris JS filter; DocType acuan: Stock Ledger Entry |
| STK-07-014 | - | Laporan (Script Report): Incorrect Serial and Batch Bundle | M | 3 | `erp_stock` | FRM-08-001, STK-05-011 | 185 baris Python, 63 baris JS filter; DocType acuan: Serial and Batch Bundle |
| STK-07-015 | - | Laporan (Script Report): Incorrect Stock Value Report | M | 3 | `erp_stock` | FRM-08-001, STK-05-015 | 195 baris Python, 37 baris JS filter; DocType acuan: Stock Ledger Entry |
| STK-07-016 | - | Laporan (Script Report): Item Balance (Simple) | S | 3 | `erp_stock` | FRM-08-001, STK-02-002 | 66 baris Python, 0 baris JS filter; DocType acuan: Bin |
| STK-07-017 | - | Laporan (Script Report): Item Price Stock | M | 3 | `erp_stock` | FRM-08-001, STK-02-005 | 216 baris Python, 13 baris JS filter; DocType acuan: Item |
| STK-07-018 | - | Laporan (Script Report): Item Prices | M | 3 | `erp_stock` | FRM-08-001, STK-05-015 | 254 baris Python, 14 baris JS filter; DocType acuan: Stock Ledger Entry |
| STK-07-019 | - | Laporan (Script Report): Item Shortage Report | M | 3 | `erp_stock` | FRM-08-001, STK-02-002 | 182 baris Python, 27 baris JS filter; DocType acuan: Bin |
| STK-07-020 | - | Laporan (Script Report): Item Variant Details | M | 3 | `erp_stock` | FRM-08-001, STK-02-005 | 347 baris Python, 30 baris JS filter; DocType acuan: Item |
| STK-07-021 | - | Laporan (Script Report): Item Where Used | M | 3 | `erp_stock` | FRM-08-001, STK-02-005 | 529 baris Python, 26 baris JS filter; DocType acuan: Item |
| STK-07-022 | - | Laporan (Script Report): Item Wise Consumption | M | 3 | `erp_stock` | FRM-08-001, STK-05-015 | 218 baris Python, 28 baris JS filter; DocType acuan: Stock Ledger Entry |
| STK-07-023 | - | Laporan (Report Builder): Item-wise Price List Rate | S | 3 | `erp_stock` | FRM-08-001, STK-02-010 | 0 baris Python, 0 baris JS filter; DocType acuan: Item Price |
| STK-07-024 | - | Laporan (Script Report): Items To Be Requested | S | 3 | `erp_stock` | FRM-08-001, STK-05-005 | 61 baris Python, 0 baris JS filter; DocType acuan: Material Request |
| STK-07-025 | - | Laporan (Script Report): Itemwise Recommended Reorder Level | M | 3 | `erp_stock` | FRM-08-001, STK-02-005 | 171 baris Python, 32 baris JS filter; DocType acuan: Item |
| STK-07-026 | - | Laporan (Script Report): Landed Cost Report | M | 3 | `erp_stock` | FRM-08-001, STK-05-004 | 176 baris Python, 60 baris JS filter; DocType acuan: Landed Cost Voucher |
| STK-07-027 | - | Laporan (Query Report): Material Requests for which Supplier Quotations are not created | S | 3 | `erp_stock` | FRM-08-001, STK-05-005 | 0 baris Python, 0 baris JS filter; DocType acuan: Material Request |
| STK-07-028 | - | Laporan (Script Report): Negative Batch Report | M | 3 | `erp_stock` | FRM-08-001, STK-05-011 | 162 baris Python, 44 baris JS filter; DocType acuan: Serial and Batch Bundle |
| STK-07-029 | - | Laporan (Script Report): Product Bundle Balance | M | 3 | `erp_stock` | FRM-08-001, STK-05-015 | 281 baris Python, 70 baris JS filter; DocType acuan: Stock Ledger Entry |
| STK-07-030 | - | Laporan (Script Report): Purchase Receipt Trends | S | 3 | `erp_stock` | FRM-08-001, STK-05-008 | 58 baris Python, 4 baris JS filter; DocType acuan: Purchase Receipt |
| STK-07-031 | - | Laporan (Query Report): Requested Items To Be Transferred | S | 3 | `erp_stock` | FRM-08-001, STK-05-014 | 0 baris Python, 0 baris JS filter; DocType acuan: Stock Entry |
| STK-07-032 | - | Laporan (Script Report): Reserved Stock | M | 3 | `erp_stock` | FRM-08-001, STK-05-017 | 241 baris Python, 174 baris JS filter; DocType acuan: Stock Reservation Entry |
| STK-07-033 | - | Laporan (Script Report): Serial No Ledger | M | 3 | `erp_stock` | FRM-08-001, STK-05-015 | 214 baris Python, 71 baris JS filter; DocType acuan: Stock Ledger Entry |
| STK-07-034 | - | Laporan (Report Builder): Serial No Service Contract Expiry | S | 3 | `erp_stock` | FRM-08-001, STK-02-017 | 0 baris Python, 0 baris JS filter; DocType acuan: Serial No |
| STK-07-035 | - | Laporan (Report Builder): Serial No Status | S | 3 | `erp_stock` | FRM-08-001, STK-02-017 | 0 baris Python, 0 baris JS filter; DocType acuan: Serial No |
| STK-07-036 | - | Laporan (Report Builder): Serial No Warranty Expiry | S | 3 | `erp_stock` | FRM-08-001, STK-02-017 | 0 baris Python, 0 baris JS filter; DocType acuan: Serial No |
| STK-07-037 | - | Laporan (Script Report): Serial No and Batch Traceability | L | 3 | `erp_stock` | FRM-08-001, STK-05-011 | 843 baris Python, 87 baris JS filter; DocType acuan: Serial and Batch Bundle |
| STK-07-038 | - | Laporan (Script Report): Serial and Batch Summary | M | 3 | `erp_stock` | FRM-08-001, STK-05-011 | 306 baris Python, 102 baris JS filter; DocType acuan: Serial and Batch Bundle |
| STK-07-039 | - | Laporan (Script Report): Serial and Batch Wise Stock Balance | M | 3 | `erp_stock` | FRM-08-001, STK-05-015 | 214 baris Python, 36 baris JS filter; DocType acuan: Stock Ledger Entry |
| STK-07-040 | - | Laporan (Script Report): Stock Ageing | XL | 3 | `erp_stock` | FRM-08-001, STK-02-005 | 1450 baris Python, 75 baris JS filter; DocType acuan: Item |
| STK-07-041 | - | Laporan (Script Report): Stock Analytics | M | 3 | `erp_stock` | FRM-08-001, STK-05-014 | 408 baris Python, 140 baris JS filter; DocType acuan: Stock Entry |
| STK-07-042 | dikerjakan | Laporan (Script Report): Stock Balance | L | 3 | `erp_stock` | FRM-08-001, STK-05-015 | 23 Des 2026 (sesi stock): Script Report inti: saldo awal/masuk/keluar/akhir per item-gudang, filter company, tanggal, item, item group, brand, gudang, wareho... |
| STK-07-043 | dikerjakan | Laporan (Script Report): Stock Ledger | L | 3 | `erp_stock` | FRM-08-001, STK-05-015 | 23 Des 2026 (sesi stock): Script Report: rentang tanggal, filter item/brand/item group/gudang/voucher/project/company, User Permission gudang, baris `'Openin... |
| STK-07-044 | - | Laporan (Script Report): Stock Ledger Entries of Cancelled Vouchers | M | 3 | `erp_stock` | FRM-08-001, STK-05-015 | 325 baris Python, 81 baris JS filter; DocType acuan: Stock Ledger Entry |
| STK-07-045 | - | Laporan (Script Report): Stock Ledger Invariant Check | M | 3 | `erp_stock` | FRM-08-001, STK-05-015 | 376 baris Python, 90 baris JS filter; DocType acuan: Stock Ledger Entry |
| STK-07-046 | - | Laporan (Script Report): Stock Ledger Variance | M | 3 | `erp_stock` | FRM-08-001, STK-05-015 | 297 baris Python, 123 baris JS filter; DocType acuan: Stock Ledger Entry |
| STK-07-047 | selesai | Laporan (Script Report): Stock Projected Qty | M | 3 | `erp_stock` | FRM-08-001, STK-02-005 | 23 Des 2026 (sesi stock): Script Report: filter company, gudang (subtree), item, item group, brand, `include_uom`, POS reserved (bila DocType POS Invoice ter... |
| STK-07-048 | - | Laporan (Script Report): Stock Qty vs Batch Qty | M | 3 | `erp_stock` | FRM-08-001, STK-02-005 | 131 baris Python, 74 baris JS filter; DocType acuan: Item |
| STK-07-049 | - | Laporan (Script Report): Stock Qty vs Serial No Count | M | 3 | `erp_stock` | FRM-08-001, STK-02-005 | 344 baris Python, 69 baris JS filter; DocType acuan: Item |
| STK-07-050 | - | Laporan (Script Report): Stock Valuation Comparison | L | 3 | `erp_stock` | FRM-08-001, STK-05-015 | 564 baris Python, 283 baris JS filter; DocType acuan: Stock Ledger Entry |
| STK-07-051 | - | Laporan (Script Report): Stock and Account Value Comparison | L | 3 | `erp_stock` | FRM-08-001, STK-05-015 | 507 baris Python, 107 baris JS filter; DocType acuan: Stock Ledger Entry |
| STK-07-052 | - | Laporan (Script Report): Total Stock Summary | S | 3 | `erp_stock` | FRM-08-001, STK-05-014 | 70 baris Python, 26 baris JS filter; DocType acuan: Stock Entry |
| STK-07-053 | - | Laporan (Script Report): Warehouse Wise Stock Balance | S | 3 | `erp_stock` | FRM-08-001, STK-05-015 | 115 baris Python, 25 baris JS filter; DocType acuan: Stock Ledger Entry |
| STK-07-054 | - | Laporan (Script Report): Warehouse wise Item Balance Age and Value | M | 3 | `erp_stock` | FRM-08-001, STK-05-015 | 232 baris Python, 94 baris JS filter; DocType acuan: Stock Ledger Entry |

## STK-08 Job terjadwal dan event

**Kriteria selesai:** Terdaftar di scheduler/event bus `frappe_core`; idempoten bila diulang; dicatat di log job.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| STK-08-001 | - | Job cron 0/15 * * * *: `erpnext.stock.doctype.repost_item_valuation.repost_item_valuation.run_parallel_reposting` | S | 3 | `erp_stock` | FRM-07-002 | - |
| STK-08-002 | - | Job hourly_maintenance: `erpnext.stock.doctype.repost_item_valuation.repost_item_valuation.repost_entries` | S | 3 | `erp_stock` | FRM-07-002 | - |
| STK-08-003 | - | Job daily_maintenance: `erpnext.stock.doctype.serial_no.serial_no.update_maintenance_status` | S | 3 | `erp_stock` | FRM-07-002 | - |
| STK-08-004 | - | Job daily_maintenance: `erpnext.stock.reorder_item.reorder_item` | S | 3 | `erp_stock` | FRM-07-002 | - |
| STK-08-005 | - | Job weekly: `erpnext.stock.stock_ledger_audit.audit_stock_ledger_entries` | S | 3 | `erp_stock` | FRM-07-002 | - |
| STK-08-006 | - | Event `*`.validate -> `erpnext.stock.doctype.company_restriction.company_restriction.validate_transaction_company` | S | 3 | `erp_stock` | FRM-04-005 | - |
| STK-08-007 | - | Event `('Item', 'Customer', 'Supplier')`.validate -> `erpnext.stock.doctype.company_restriction.company_restriction.validate_allowed_companies` | S | 3 | `erp_stock` | FRM-04-005 | - |

## STK-09 Endpoint API

**Kriteria selesai:** Kontrak request/response terdokumentasi; permission dicek; tes API lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| STK-09-001 | - | Endpoint API di `stock/dashboard/item_dashboard.py` (2) | S | 3 | `erp_stock` | FRM-06-002 | get_data, make_stock_entry |
| STK-09-002 | - | Endpoint API di `stock/dashboard/warehouse_capacity_dashboard.py` (1) | S | 3 | `erp_stock` | FRM-06-002 | get_data |
| STK-09-003 | - | Endpoint API di `stock/dashboard_chart_source/stock_value_by_item_group/stock_value_by_item_group.py` (1) | S | 3 | `erp_stock` | FRM-06-002 | get |
| STK-09-004 | - | Endpoint API di `stock/dashboard_chart_source/warehouse_wise_stock_value/warehouse_wise_stock_value.py` (1) | S | 3 | `erp_stock` | FRM-06-002 | get |
| STK-09-005 | - | Endpoint API di `stock/doctype/batch/batch.py` (5) | S | 1 | `erp_stock_core` | FRM-06-002 | get_batch_qty, get_batches_by_oldest, get_pos_reserved_batch_qty, recalculate_batch_qty, split_batch |
| STK-09-006 | - | Endpoint API di `stock/doctype/bin/bin.py` (1) | S | 1 | `erp_stock_core` | FRM-06-002 | recalculate_values |
| STK-09-007 | - | Endpoint API di `stock/doctype/company_restriction/company_restriction.py` (1) | S | 2 | `erp_party` | FRM-06-002 | company_query |
| STK-09-008 | - | Endpoint API di `stock/doctype/delivery_note/delivery_note.py` (1) | S | 3 | `erp_stock` | FRM-06-002 | update_delivery_note_status |
| STK-09-009 | - | Endpoint API di `stock/doctype/delivery_note/mapper.py` (2) | S | 3 | `erp_stock` | FRM-06-002 | make_inter_company_purchase_receipt, make_sales_return |
| STK-09-010 | - | Endpoint API di `stock/doctype/delivery_trip/delivery_trip.py` (5) | S | 3 | `erp_stock` | FRM-06-002 | get_contact_and_address, get_contact_display, get_driver_email, notify_customers, process_route |
| STK-09-011 | - | Endpoint API di `stock/doctype/inventory_dimension/inventory_dimension.py` (4) | S | 1 | `erp_stock_core` | FRM-06-002 | delete_dimension, get_inventory_dimensions, get_inventory_documents, get_parent_fields |
| STK-09-012 | - | Endpoint API di `stock/doctype/item/item.py` (6) | S | 1 | `erp_stock_core` | FRM-06-002 | get_asset_naming_series, get_item_attribute, get_item_details, get_item_prices, get_uom_conv_factor, make_opening_stock_entry |
| STK-09-013 | - | Endpoint API di `stock/doctype/item_alternative/item_alternative.py` (1) | S | 1 | `erp_stock_core` | FRM-06-002 | get_alternative_items |
| STK-09-014 | - | Endpoint API di `stock/doctype/item_manufacturer/item_manufacturer.py` (1) | S | 1 | `erp_stock_core` | FRM-06-002 | get_item_manufacturer_part_no |
| STK-09-015 | - | Endpoint API di `stock/doctype/item_standard_cost/item_standard_cost.py` (1) | S | 3 | `erp_stock` | FRM-06-002 | get_standard_cost_items |
| STK-09-016 | - | Endpoint API di `stock/doctype/landed_cost_voucher/landed_cost_voucher.py` (4) | S | 3 | `erp_stock` | FRM-06-002 | get_items_from_purchase_receipts, get_receipt_document_details, get_vendor_invoice_amount, get_vendor_invoices |
| STK-09-017 | - | Endpoint API di `stock/doctype/material_request/mapper.py` (4) | S | 3 | `erp_stock` | FRM-06-002 | get_item_default_suppliers, get_items_based_on_default_supplier, make_in_transit_stock_entry, make_purchase_orders_by_supplier |
| STK-09-018 | - | Endpoint API di `stock/doctype/material_request/material_request.py` (3) | S | 3 | `erp_stock` | FRM-06-002 | get_material_requests_based_on_supplier, raise_work_orders, update_status |
| STK-09-019 | - | Endpoint API di `stock/doctype/packed_item/packed_item.py` (1) | S | 3 | `erp_stock` | FRM-06-002 | get_items_from_product_bundle |
| STK-09-020 | - | Endpoint API di `stock/doctype/packing_slip/packing_slip.py` (1) | S | 3 | `erp_stock` | FRM-06-002 | item_details |
| STK-09-021 | - | Endpoint API di `stock/doctype/pick_list/mapper.py` (4) | S | 3 | `erp_stock` | FRM-06-002 | create_delivery, create_delivery_note, create_dn_for_pick_lists, create_stock_entry |
| STK-09-022 | - | Endpoint API di `stock/doctype/pick_list/pick_list.py` (7) | M | 3 | `erp_stock` | FRM-06-002 | cancel_stock_reservation_entries, create_stock_reservation_entries, get_item_details, get_pending_work_orders, get_pick_list_query, get_stock_availability, s... |
| STK-09-023 | - | Endpoint API di `stock/doctype/purchase_receipt/mapper.py` (3) | S | 3 | `erp_stock` | FRM-06-002 | make_inter_company_delivery_note, make_purchase_return, make_purchase_return_against_rejected_warehouse |
| STK-09-024 | - | Endpoint API di `stock/doctype/purchase_receipt/purchase_receipt.py` (2) | S | 3 | `erp_stock` | FRM-06-002 | make_lcv, update_purchase_receipt_status |
| STK-09-025 | - | Endpoint API di `stock/doctype/putaway_rule/putaway_rule.py` (2) | S | 1 | `erp_stock_core` | FRM-06-002 | apply_putaway_rule, get_available_putaway_capacity |
| STK-09-026 | - | Endpoint API di `stock/doctype/quality_inspection/quality_inspection.py` (4) | S | 3 | `erp_stock` | FRM-06-002 | get_item_specification_details, get_quality_inspection_template, item_query, quality_inspection_query |
| STK-09-027 | - | Endpoint API di `stock/doctype/quick_stock_balance/quick_stock_balance.py` (1) | S | 3 | `erp_stock` | FRM-06-002 | get_stock_item_details |
| STK-09-028 | - | Endpoint API di `stock/doctype/repost_item_valuation/repost_item_valuation.py` (4) | S | 1 | `erp_stock_core` | FRM-06-002 | bulk_restart_reposting, execute_repost_item_valuation, restart_reposting, set_company |
| STK-09-029 | - | Endpoint API di `stock/doctype/serial_and_batch_bundle/api.py` (7) | M | 1 | `erp_stock_core` | FRM-06-002 | add_serial_batch_ledgers, get_auto_data, get_serial_batch_ledgers, get_serial_batch_numbers, get_serial_batch_scan, is_duplicate_serial_no, item_query |
| STK-09-030 | - | Endpoint API di `stock/doctype/serial_and_batch_bundle/csv_import.py` (2) | S | 1 | `erp_stock_core` | FRM-06-002 | download_blank_csv_template, read_serial_batch_csv |
| STK-09-031 | - | Endpoint API di `stock/doctype/serial_and_batch_bundle/inline_editor.py` (3) | S | 1 | `erp_stock_core` | FRM-06-002 | download_bundle_entries_csv, get_bundle_entries, upsert_bundle_entries |
| STK-09-032 | - | Endpoint API di `stock/doctype/serial_and_batch_bundle/serial_and_batch_bundle.py` (2) | S | 1 | `erp_stock_core` | FRM-06-002 | add_serial_batch, set_warehouse |
| STK-09-033 | - | Endpoint API di `stock/doctype/serial_no/serial_no.py` (2) | S | 1 | `erp_stock_core` | FRM-06-002 | auto_fetch_serial_number, get_pos_reserved_serial_nos |
| STK-09-034 | - | Endpoint API di `stock/doctype/shipment/shipment.py` (3) | S | 3 | `erp_stock` | FRM-06-002 | get_address_name, get_company_contact, get_contact_name |
| STK-09-035 | - | Endpoint API di `stock/doctype/stock_closing_entry/stock_closing_entry.py` (2) | S | 1 | `erp_stock_core` | FRM-06-002 | enqueue_job, regenerate_closing_balance |
| STK-09-036 | - | Endpoint API di `stock/doctype/stock_entry/services/manufacturing.py` (2) | S | 3 | `erp_stock` | FRM-06-002 | move_sample_to_retention_warehouse, validate_sample_quantity |
| STK-09-037 | - | Endpoint API di `stock/doctype/stock_entry/services/serial_batch.py` (3) | S | 3 | `erp_stock` | FRM-06-002 | get_expired_batch_items, get_fg_mapping, set_fg_mapping |
| STK-09-038 | - | Endpoint API di `stock/doctype/stock_entry/services/subcontracting.py` (1) | S | 3 | `erp_stock` | FRM-06-002 | get_items_from_subcontract_order |
| STK-09-039 | - | Endpoint API di `stock/doctype/stock_entry/stock_entry.py` (8) | M | 3 | `erp_stock` | FRM-06-002 | get_item_details, get_items, get_pending_work_orders, get_stock_and_rate, get_uom_details, get_warehouse_details, get_work_order_details, set_items_for_stock_in |
| STK-09-040 | - | Endpoint API di `stock/doctype/stock_entry/stock_entry_utils.py` (1) | S | 3 | `erp_stock` | FRM-06-002 | make_stock_entry |
| STK-09-041 | - | Endpoint API di `stock/doctype/stock_reconciliation/stock_reconciliation.py` (3) | S | 3 | `erp_stock` | FRM-06-002 | get_difference_account, get_items, get_stock_balance_for |
| STK-09-042 | - | Endpoint API di `stock/doctype/stock_reposting_settings/stock_reposting_settings.py` (1) | S | 3 | `erp_stock` | FRM-06-002 | convert_to_item_wh_reposting |
| STK-09-043 | - | Endpoint API di `stock/doctype/stock_reservation_entry/stock_reservation_entry.py` (1) | S | 3 | `erp_stock` | FRM-06-002 | get_stock_reservation_entries_for_voucher |
| STK-09-044 | - | Endpoint API di `stock/doctype/stock_settings/stock_settings.py` (1) | S | 1 | `erp_stock_core` | FRM-06-002 | get_enable_stock_uom_editing |
| STK-09-045 | - | Endpoint API di `stock/doctype/warehouse/warehouse.py` (4) | S | 1 | `erp_stock_core` | FRM-06-002 | add_node, convert_to_group_or_ledger, get_children, get_warehouses_for_reorder |
| STK-09-046 | - | Endpoint API di `stock/get_item_details.py` (16) | M | 2 | `erp_transactions` | FRM-06-002 | apply_price_list, calculate_service_end_date, get_batch_based_item_price, get_batch_qty, get_bin_details, get_blanket_order_details, get_conversion_factor, g... |
| STK-09-047 | - | Endpoint API di `stock/page/valuation_rate_breakdown/valuation_rate_breakdown.py` (3) | S | 3 | `erp_stock` | FRM-06-002 | get_stock_breakdown, get_valuation_steps, repost_from_entry |
| STK-09-048 | - | Endpoint API di `stock/report/incorrect_serial_and_batch_bundle/incorrect_serial_and_batch_bundle.py` (1) | S | 3 | `erp_stock` | FRM-06-002 | fix_sabb_entries |
| STK-09-049 | - | Endpoint API di `stock/report/serial_and_batch_summary/serial_and_batch_summary.py` (3) | S | 3 | `erp_stock` | FRM-06-002 | get_batch_nos, get_serial_nos, get_voucher_type |
| STK-09-050 | - | Endpoint API di `stock/report/serial_and_batch_wise_stock_balance/serial_and_batch_wise_stock_balance.py` (1) | S | 3 | `erp_stock` | FRM-06-002 | has_stock_closing_entry_before |
| STK-09-051 | - | Endpoint API di `stock/report/stock_and_account_value_comparison/stock_and_account_value_comparison.py` (2) | S | 3 | `erp_stock` | FRM-06-002 | create_gl_reposting_entries, create_reposting_entries |
| STK-09-052 | - | Endpoint API di `stock/report/stock_ledger_entries_of_cancelled_vouchers/stock_ledger_entries_of_cancelled_vouchers.py` (1) | S | 3 | `erp_stock` | FRM-06-002 | fix_uncancelled_entries |
| STK-09-053 | - | Endpoint API di `stock/report/stock_ledger_invariant_check/stock_ledger_invariant_check.py` (1) | S | 3 | `erp_stock` | FRM-06-002 | create_reposting_entries |
| STK-09-054 | - | Endpoint API di `stock/report/stock_qty_vs_batch_qty/stock_qty_vs_batch_qty.py` (1) | S | 3 | `erp_stock` | FRM-06-002 | update_batch_qty |
| STK-09-055 | - | Endpoint API di `stock/report/stock_qty_vs_serial_no_count/stock_qty_vs_serial_no_count.py` (1) | S | 3 | `erp_stock` | FRM-06-002 | sync_serial_no_status |
| STK-09-056 | - | Endpoint API di `stock/report/stock_valuation_comparison/stock_valuation_comparison.py` (3) | S | 3 | `erp_stock` | FRM-06-002 | get_repost_preview, make_adjustment_entry, make_repost_entries |
| STK-09-057 | - | Endpoint API di `stock/utils.py` (4) | S | 1 | `erp_stock_core` | FRM-06-002 | get_incoming_rate, get_latest_stock_qty, get_stock_balance, scan_barcode |

## STK-10 UI (bergantung keputusan frontend)

**Kriteria selesai:** Form/list berfungsi setara dengan JS lama sesuai keputusan frontend.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| STK-10-001 | - | UI form/list: Batch | M | 1 | `erp_stock_core` | FRM-01-003 | 267 baris JS |
| STK-10-002 | - | UI form/list: Bin | S | 1 | `erp_stock_core` | FRM-01-003 | 25 baris JS |
| STK-10-003 | - | UI form/list: Customs Tariff Number | S | 1 | `erp_stock_core` | FRM-01-003 | 6 baris JS |
| STK-10-004 | - | UI form/list: Delivery Note | M | 3 | `erp_stock` | FRM-01-003 | 596 baris JS |
| STK-10-005 | - | UI form/list: Delivery Settings | S | 3 | `erp_stock` | FRM-01-003 | 12 baris JS |
| STK-10-006 | - | UI form/list: Delivery Trip | M | 3 | `erp_stock` | FRM-01-003 | 249 baris JS |
| STK-10-007 | - | UI form/list: Inventory Dimension | S | 1 | `erp_stock_core` | FRM-01-003 | 147 baris JS |
| STK-10-008 | - | UI form/list: Item | XL | 1 | `erp_stock_core` | FRM-01-003 | 1781 baris JS |
| STK-10-009 | - | UI form/list: Item Alternative | S | 1 | `erp_stock_core` | FRM-01-003 | 14 baris JS |
| STK-10-010 | - | UI form/list: Item Attribute | S | 1 | `erp_stock_core` | FRM-01-003 | 13 baris JS |
| STK-10-011 | - | UI form/list: Item Lead Time | S | 1 | `erp_stock_core` | FRM-01-003 | 60 baris JS |
| STK-10-012 | - | UI form/list: Item Manufacturer | S | 1 | `erp_stock_core` | FRM-01-003 | 7 baris JS |
| STK-10-013 | - | UI form/list: Item Price | S | 1 | `erp_stock_core` | FRM-01-003 | 68 baris JS |
| STK-10-014 | - | UI form/list: Item Standard Cost | S | 3 | `erp_stock` | FRM-01-003 | 45 baris JS |
| STK-10-015 | - | UI form/list: Item Variant Settings | S | 3 | `erp_stock` | FRM-01-003 | 54 baris JS |
| STK-10-016 | - | UI form/list: Landed Cost Voucher | M | 3 | `erp_stock` | FRM-01-003 | 233 baris JS |
| STK-10-017 | - | UI form/list: Manufacturer | S | 1 | `erp_stock_core` | FRM-01-003 | 14 baris JS |
| STK-10-018 | - | UI form/list: Material Request | L | 3 | `erp_stock` | FRM-01-003 | 915 baris JS |
| STK-10-019 | - | UI form/list: Packing Slip | S | 3 | `erp_stock` | FRM-01-003 | 46 baris JS |
| STK-10-020 | - | UI form/list: Pick List | L | 3 | `erp_stock` | FRM-01-003 | 634 baris JS |
| STK-10-021 | - | UI form/list: Price List | S | 1 | `erp_stock_core` | FRM-01-003 | 14 baris JS |
| STK-10-022 | - | UI form/list: Purchase Receipt | M | 3 | `erp_stock` | FRM-01-003 | 578 baris JS |
| STK-10-023 | - | UI form/list: Putaway Rule | S | 1 | `erp_stock_core` | FRM-01-003 | 60 baris JS |
| STK-10-024 | - | UI form/list: Quality Inspection | S | 3 | `erp_stock` | FRM-01-003 | 110 baris JS |
| STK-10-025 | - | UI form/list: Quality Inspection Parameter | S | 1 | `erp_stock_core` | FRM-01-003 | 7 baris JS |
| STK-10-026 | - | UI form/list: Quality Inspection Parameter Group | S | 1 | `erp_stock_core` | FRM-01-003 | 7 baris JS |
| STK-10-027 | - | UI form/list: Quality Inspection Template | S | 1 | `erp_stock_core` | FRM-01-003 | 6 baris JS |
| STK-10-028 | - | UI form/list: Quick Stock Balance | S | 3 | `erp_stock` | FRM-01-003 | 91 baris JS |
| STK-10-029 | - | UI form/list: Repost Item Valuation | M | 1 | `erp_stock_core` | FRM-01-003 | 209 baris JS |
| STK-10-030 | - | UI form/list: Serial No | S | 1 | `erp_stock_core` | FRM-01-003 | 42 baris JS |
| STK-10-031 | - | UI form/list: Serial and Batch Bundle | M | 1 | `erp_stock_core` | FRM-01-003 | 276 baris JS |
| STK-10-032 | - | UI form/list: Shipment | M | 3 | `erp_stock` | FRM-01-003 | 495 baris JS |
| STK-10-033 | - | UI form/list: Shipment Parcel Template | S | 1 | `erp_stock_core` | FRM-01-003 | 7 baris JS |
| STK-10-034 | - | UI form/list: Stock Closing Balance | S | 1 | `erp_stock_core` | FRM-01-003 | 8 baris JS |
| STK-10-035 | - | UI form/list: Stock Closing Entry | S | 1 | `erp_stock_core` | FRM-01-003 | 49 baris JS |
| STK-10-036 | - | UI form/list: Stock Entry | XL | 3 | `erp_stock` | FRM-01-003 | 1973 baris JS |
| STK-10-037 | - | UI form/list: Stock Entry Type | S | 1 | `erp_stock_core` | FRM-01-003 | 7 baris JS |
| STK-10-038 | - | UI form/list: Stock Ledger Entry | S | 1 | `erp_stock_core` | FRM-01-003 | 8 baris JS |
| STK-10-039 | - | UI form/list: Stock Reconciliation | M | 3 | `erp_stock` | FRM-01-003 | 413 baris JS |
| STK-10-040 | - | UI form/list: Stock Reposting Settings | S | 3 | `erp_stock` | FRM-01-003 | 23 baris JS |
| STK-10-041 | - | UI form/list: Stock Reservation Entry | M | 3 | `erp_stock` | FRM-01-003 | 156 baris JS |
| STK-10-042 | - | UI form/list: Stock Settings | S | 1 | `erp_stock_core` | FRM-01-003 | 150 baris JS |
| STK-10-043 | - | UI form/list: UOM Category | S | 1 | `erp_stock_core` | FRM-01-003 | 6 baris JS |
| STK-10-044 | - | UI form/list: Warehouse | S | 1 | `erp_stock_core` | FRM-01-003 | 144 baris JS |
| STK-10-045 | - | UI form/list: Warehouse Type | S | 1 | `erp_stock_core` | FRM-01-003 | 7 baris JS |

## STK-11 Uji integrasi dan penerimaan modul

**Kriteria selesai:** Alur bisnis utama modul berjalan ujung ke ujung di Rust dan hasilnya cocok dengan ERPNext Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| STK-11-001 | - | Uji alur ujung ke ujung modul Stock (differential test vs ERPNext Python) | L | 4 | `erp_manufacturing` | STK-05-001, STK-05-002, STK-05-003, STK-06-001, STK-06-002, STK-06-003, FRM-11-001 | - |
