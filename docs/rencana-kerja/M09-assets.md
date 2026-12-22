# M09. Assets

Analisis modul: [../modules/09-assets.md](../modules/09-assets.md).  
Crate: `erp_assets` (fase 4).  
Butuh crate lain selesai lebih dulu: `frappe_core`, `erp_accounts_core`, `erp_setup`, `erp_stock_core`, `erp_transactions`.

**Jumlah tugas:** 54  
**Selesai:** 3 tugas, 5 dari 145 poin  
**Total poin relatif:** 145  
**Sebaran ukuran:** S 32, M 15, L 6, XL 1

| Paket | Nama | Tugas | Poin |
|---|---|---|---|
| AST-01 | Model dan skema | 1 | 3 |
| AST-02 | Master data | 6 | 12 |
| AST-04 | Logika inti (engine) | 7 | 18 |
| AST-05 | Dokumen transaksi | 8 | 56 |
| AST-07 | Laporan | 3 | 10 |
| AST-08 | Job terjadwal dan event | 4 | 4 |
| AST-09 | Endpoint API | 10 | 14 |
| AST-10 | UI (bergantung keputusan frontend) | 14 | 25 |
| AST-11 | Uji integrasi dan penerimaan modul | 1 | 3 |

## AST-01 Model dan skema

**Kriteria selesai:** Struct Rust dibangkitkan dari JSON DocType (termasuk child table); tabel kompatibel dengan skema `tab<DocType>`; round-trip baca/tulis lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| AST-01-001 | selesai | Model 26 DocType (12 child table) untuk `erp_assets` | M | 4 | `erp_assets` | FRM-02-002, FRM-03-002 | Struct dibangkitkan di crates/erp_assets/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |

## AST-02 Master data

**Kriteria selesai:** Validasi, naming, default, dan permission sama dengan Python; hook controller diport; tes Python DocType ini diport dan lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| AST-02-001 | - | Master: Asset Activity | S | 4 | `erp_assets` | AST-01-001, FRM-04-002 | 54 baris controller, 46 baris tes |
| AST-02-002 | - | Master: Asset Category | M | 4 | `erp_assets` | AST-01-001, FRM-04-002 | 306 baris controller, 180 baris tes; child: Asset Category Account, Asset Finance Book |
| AST-02-003 | - | Master: Asset Maintenance | M | 4 | `erp_assets` | AST-01-001, FRM-04-002 | 292 baris controller, 402 baris tes; child: Asset Maintenance Task |
| AST-02-004 | selesai | Master: Asset Maintenance Team | S | 4 | `erp_assets` | AST-01-001, FRM-04-002 | Logika controller diport (pesan memakai id user, bukan nama tampilan): crates/erp_assets/src/team.rs, tests/team.rs (memory+PG). |
| AST-02-005 | selesai | Master: Asset Shift Factor | S | 4 | `erp_assets` | AST-01-001, FRM-04-002 | Logika controller Python diport penuh: crates/erp_assets/src/masters.rs; test tests/masters.rs (memory+PG). |
| AST-02-006 | - | Master (pohon): Location | M | 4 | `erp_assets` | AST-01-001, FRM-04-002, FRM-03-005 | 250 baris controller, 161 baris tes |

## AST-04 Logika inti (engine)

**Kriteria selesai:** Fungsi publik diport dengan unit test; untuk perhitungan uang/stok ada golden test yang dibandingkan dengan output Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| AST-04-001 | - | Port `assets/doctype/asset/depreciation.py` | L | 4 | `erp_assets` | AST-01-001, TRX-04-001 | 944 baris Python |
| AST-04-002 | - | Port `assets/doctype/asset_depreciation_schedule/deppreciation_schedule_controller.py` | M | 4 | `erp_assets` | AST-01-001, TRX-04-001 | 585 baris Python |
| AST-04-003 | - | Port `assets/doctype/asset/mapper.py` | M | 4 | `erp_assets` | AST-01-001, TRX-04-001 | 420 baris Python |
| AST-04-004 | - | Port `assets/doctype/asset_capitalization/services/gl_composer.py` | S | 4 | `erp_assets` | AST-01-001, TRX-04-001 | 142 baris Python |
| AST-04-005 | - | Port `assets/doctype/asset_repair/services/gl_composer.py` | S | 4 | `erp_assets` | AST-01-001, TRX-04-001 | 129 baris Python |
| AST-04-006 | - | Port `assets/doctype/asset_depreciation_schedule/depreciation_methods.py` | S | 4 | `erp_assets` | AST-01-001, TRX-04-001 | 120 baris Python |
| AST-04-007 | - | Port 1 file utilitas kecil | S | 4 | `erp_assets` | AST-01-001 | 8 baris Python |

## AST-05 Dokumen transaksi

**Kriteria selesai:** Siklus Draft -> Submit -> Cancel -> Amend berjalan; posting GL/stok (bila ada) identik dengan Python pada data uji (differential test); status dokumen sumber ikut ter-update; tes Python diport dan lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| AST-05-001 | - | Transaksi: Asset | XL | 4 | `erp_assets` | AST-01-001, FRM-04-002, AST-04-001, AST-04-002, TRX-04-001 | 1538 baris controller, 3225 baris tes; posting GL; child: Asset Finance Book |
| AST-05-002 | - | Transaksi: Asset Capitalization | L | 4 | `erp_assets` | AST-01-001, FRM-04-002, AST-04-001, AST-04-002, TRX-04-005 | 917 baris controller, 926 baris tes; posting GL, posting stok; child: Asset Capitalization Asset Item, Asset Capitalization Service Item, Asset Capitalizatio... |
| AST-05-003 | - | Transaksi: Asset Depreciation Schedule | L | 4 | `erp_assets` | AST-01-001, FRM-04-002, AST-04-001, AST-04-002 | 410 baris controller, 1579 baris tes; child: Depreciation Schedule |
| AST-05-004 | - | Transaksi: Asset Maintenance Log | M | 4 | `erp_assets` | AST-01-001, FRM-04-002, AST-04-001, AST-04-002 | 168 baris controller, 160 baris tes |
| AST-05-005 | - | Transaksi: Asset Movement | M | 4 | `erp_assets` | AST-01-001, FRM-04-002, AST-04-001, AST-04-002 | 249 baris controller, 267 baris tes; child: Asset Movement Item |
| AST-05-006 | - | Transaksi: Asset Repair | L | 4 | `erp_assets` | AST-01-001, FRM-04-002, AST-04-001, AST-04-002, TRX-04-001 | 653 baris controller, 963 baris tes; posting GL; child: Asset Repair Consumed Item, Asset Repair Purchase Invoice |
| AST-05-007 | - | Transaksi: Asset Shift Allocation | M | 4 | `erp_assets` | AST-01-001, FRM-04-002, AST-04-001, AST-04-002 | 303 baris controller, 220 baris tes; child: Depreciation Schedule |
| AST-05-008 | - | Transaksi: Asset Value Adjustment | M | 4 | `erp_assets` | AST-01-001, FRM-04-002, AST-04-001, AST-04-002 | 323 baris controller, 621 baris tes |

## AST-07 Laporan

**Kriteria selesai:** Filter, kolom, dan total sama dengan laporan Python pada data uji yang sama.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| AST-07-001 | - | Laporan (Report Builder): Asset Activity | S | 4 | `erp_assets` | FRM-08-001, AST-02-001 | 0 baris Python, 0 baris JS filter; DocType acuan: Asset Activity |
| AST-07-002 | - | Laporan (Report Builder): Asset Maintenance | S | 4 | `erp_assets` | FRM-08-001, AST-02-003 | 0 baris Python, 0 baris JS filter; DocType acuan: Asset Maintenance |
| AST-07-003 | - | Laporan (Script Report): Fixed Asset Register | L | 4 | `erp_assets` | FRM-08-001, AST-05-001 | 623 baris Python, 108 baris JS filter; DocType acuan: Asset |

## AST-08 Job terjadwal dan event

**Kriteria selesai:** Terdaftar di scheduler/event bus `frappe_core`; idempoten bila diulang; dicatat di log job.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| AST-08-001 | - | Job daily_maintenance: `erpnext.assets.doctype.asset.asset.update_maintenance_status` | S | 4 | `erp_assets` | FRM-07-002 | - |
| AST-08-002 | - | Job daily_maintenance: `erpnext.assets.doctype.asset.asset.make_post_gl_entry` | S | 4 | `erp_assets` | FRM-07-002 | - |
| AST-08-003 | - | Job daily_maintenance: `erpnext.assets.doctype.asset_maintenance_log.asset_maintenance_log.update_asset_maintenance_log_status` | S | 4 | `erp_assets` | FRM-07-002 | - |
| AST-08-004 | - | Job daily_maintenance: `erpnext.assets.doctype.asset.depreciation.post_depreciation_entries` | S | 4 | `erp_assets` | FRM-07-002 | - |

## AST-09 Endpoint API

**Kriteria selesai:** Kontrak request/response terdokumentasi; permission dicek; tes API lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| AST-09-001 | - | Endpoint API di `assets/doctype/asset/asset.py` (6) | S | 4 | `erp_assets` | FRM-06-002 | get_asset_value_after_depreciation, get_depreciation_rate, get_item_details, get_manual_depreciation_entries, get_values_from_purchase_doc, has_active_capita... |
| AST-09-002 | - | Endpoint API di `assets/doctype/asset/depreciation.py` (5) | S | 4 | `erp_assets` | FRM-06-002 | get_disposal_account_and_cost_center, get_value_after_depreciation_on_disposal_date, make_depreciation_entry, restore_asset, scrap_asset |
| AST-09-003 | - | Endpoint API di `assets/doctype/asset/mapper.py` (8) | M | 4 | `erp_assets` | FRM-06-002 | create_asset_capitalization, create_asset_maintenance, create_asset_repair, create_asset_value_adjustment, make_asset_movement, make_journal_entry, make_sale... |
| AST-09-004 | - | Endpoint API di `assets/doctype/asset_capitalization/asset_capitalization.py` (9) | M | 4 | `erp_assets` | FRM-06-002 | get_consumed_asset_details, get_consumed_stock_item_details, get_items_tagged_to_wip_composite_asset, get_service_item_details, get_target_asset_details, get... |
| AST-09-005 | - | Endpoint API di `assets/doctype/asset_depreciation_schedule/asset_depreciation_schedule.py` (1) | S | 4 | `erp_assets` | FRM-06-002 | get_asset_depreciation_schedule |
| AST-09-006 | - | Endpoint API di `assets/doctype/asset_maintenance/asset_maintenance.py` (3) | S | 4 | `erp_assets` | FRM-06-002 | calculate_next_due_date, get_maintenance_log, get_team_members |
| AST-09-007 | - | Endpoint API di `assets/doctype/asset_maintenance_log/asset_maintenance_log.py` (1) | S | 4 | `erp_assets` | FRM-06-002 | get_maintenance_tasks |
| AST-09-008 | - | Endpoint API di `assets/doctype/asset_repair/asset_repair.py` (4) | S | 4 | `erp_assets` | FRM-06-002 | get_downtime, get_expense_accounts, get_purchase_invoice, get_unallocated_repair_cost |
| AST-09-009 | - | Endpoint API di `assets/doctype/asset_value_adjustment/asset_value_adjustment.py` (1) | S | 4 | `erp_assets` | FRM-06-002 | get_value_of_accounting_dimensions |
| AST-09-010 | - | Endpoint API di `assets/doctype/location/location.py` (2) | S | 4 | `erp_assets` | FRM-06-002 | add_node, get_children |

## AST-10 UI (bergantung keputusan frontend)

**Kriteria selesai:** Form/list berfungsi setara dengan JS lama sesuai keputusan frontend.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| AST-10-001 | - | UI form/list: Asset | L | 4 | `erp_assets` | FRM-01-003 | 1075 baris JS |
| AST-10-002 | - | UI form/list: Asset Activity | S | 4 | `erp_assets` | FRM-01-003 | 8 baris JS |
| AST-10-003 | - | UI form/list: Asset Capitalization | M | 4 | `erp_assets` | FRM-01-003 | 477 baris JS |
| AST-10-004 | - | UI form/list: Asset Category | S | 4 | `erp_assets` | FRM-01-003 | 79 baris JS |
| AST-10-005 | - | UI form/list: Asset Depreciation Schedule | S | 4 | `erp_assets` | FRM-01-003 | 65 baris JS |
| AST-10-006 | - | UI form/list: Asset Maintenance | S | 4 | `erp_assets` | FRM-01-003 | 115 baris JS |
| AST-10-007 | - | UI form/list: Asset Maintenance Log | S | 4 | `erp_assets` | FRM-01-003 | 68 baris JS |
| AST-10-008 | - | UI form/list: Asset Maintenance Team | S | 4 | `erp_assets` | FRM-01-003 | 6 baris JS |
| AST-10-009 | - | UI form/list: Asset Movement | S | 4 | `erp_assets` | FRM-01-003 | 114 baris JS |
| AST-10-010 | - | UI form/list: Asset Repair | M | 4 | `erp_assets` | FRM-01-003 | 336 baris JS |
| AST-10-011 | - | UI form/list: Asset Shift Allocation | S | 4 | `erp_assets` | FRM-01-003 | 23 baris JS |
| AST-10-012 | - | UI form/list: Asset Shift Factor | S | 4 | `erp_assets` | FRM-01-003 | 8 baris JS |
| AST-10-013 | - | UI form/list: Asset Value Adjustment | S | 4 | `erp_assets` | FRM-01-003 | 86 baris JS |
| AST-10-014 | - | UI form/list: Location | S | 4 | `erp_assets` | FRM-01-003 | 56 baris JS |

## AST-11 Uji integrasi dan penerimaan modul

**Kriteria selesai:** Alur bisnis utama modul berjalan ujung ke ujung di Rust dan hasilnya cocok dengan ERPNext Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| AST-11-001 | - | Uji alur ujung ke ujung modul Assets (differential test vs ERPNext Python) | M | 4 | `erp_assets` | AST-05-001, AST-05-002, AST-05-003, FRM-11-001 | - |
