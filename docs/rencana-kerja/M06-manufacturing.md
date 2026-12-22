# M06. Manufacturing

Analisis modul: [../modules/06-manufacturing.md](../modules/06-manufacturing.md).  
Crate: `erp_manufacturing` (fase 4).  
Butuh crate lain selesai lebih dulu: `frappe_core`, `erp_accounts_core`, `erp_setup`, `erp_stock_core`, `erp_transactions`, `erp_stock`.

**Jumlah tugas:** 151  
**Selesai:** 5 tugas, 12 dari 535 poin  
**Total poin relatif:** 535  
**Sebaran ukuran:** S 62, M 67, L 14, XL 8

| Paket | Nama | Tugas | Poin |
|---|---|---|---|
| MFG-01 | Model dan skema | 1 | 8 |
| MFG-02 | Master data | 9 | 31 |
| MFG-03 | Settings | 2 | 2 |
| MFG-04 | Logika inti (engine) | 49 | 168 |
| MFG-05 | Dokumen transaksi | 8 | 114 |
| MFG-06 | Pemetaan antar dokumen | 9 | 9 |
| MFG-07 | Laporan | 21 | 68 |
| MFG-08 | Job terjadwal dan event | 2 | 2 |
| MFG-09 | Endpoint API | 30 | 46 |
| MFG-10 | UI (bergantung keputusan frontend) | 19 | 79 |
| MFG-11 | Uji integrasi dan penerimaan modul | 1 | 8 |

## MFG-01 Model dan skema

**Kriteria selesai:** Struct Rust dibangkitkan dari JSON DocType (termasuk child table); tabel kompatibel dengan skema `tab<DocType>`; round-trip baca/tulis lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| MFG-01-001 | selesai | Model 53 DocType (34 child table) untuk `erp_manufacturing` | L | 4 | `erp_manufacturing` | FRM-02-002, FRM-03-002 | Struct dibangkitkan di crates/erp_manufacturing/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |

## MFG-02 Master data

**Kriteria selesai:** Validasi, naming, default, dan permission sama dengan Python; hook controller diport; tes Python DocType ini diport dan lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| MFG-02-001 | selesai | Master: Downtime Entry | S | 4 | `erp_manufacturing` | MFG-01-001, FRM-04-002 | Logika controller diport penuh: crates/erp_manufacturing/src/downtime.rs, tests/downtime.rs (memory+PG). |
| MFG-02-002 | - | Master: Master Production Schedule | L | 4 | `erp_manufacturing` | MFG-01-001, FRM-04-002 | 587 baris controller, 369 baris tes; child: Master Production Schedule Item, Production Plan Material Request, Production Plan Sales Order |
| MFG-02-003 | selesai | Master: Operation | S | 4 | `erp_manufacturing` | MFG-01-001, FRM-04-002 | Logika controller Python diport penuh: crates/erp_manufacturing/src/masters.rs; test tests/masters.rs (memory+PG). |
| MFG-02-004 | - | Master: Plant Floor | M | 4 | `erp_manufacturing` | MFG-01-001, FRM-04-002 | 161 baris controller, 63 baris tes |
| MFG-02-005 | - | Master: Production Plan Schedule | M | 4 | `erp_manufacturing` | MFG-01-001, FRM-04-002 | 156 baris controller, 0 baris tes |
| MFG-02-006 | - | Master: Routing | M | 4 | `erp_manufacturing` | MFG-01-001, FRM-04-002 | 124 baris controller, 196 baris tes; child: BOM Operation |
| MFG-02-007 | - | Master: Workstation | L | 4 | `erp_manufacturing` | MFG-01-001, FRM-04-002 | 535 baris controller, 649 baris tes; child: Workstation Cost, Workstation Working Hour |
| MFG-02-008 | selesai | Master: Workstation Operating Component | S | 4 | `erp_manufacturing` | MFG-01-001, FRM-04-002 | Logika controller Python diport penuh: crates/erp_manufacturing/src/masters.rs; test tests/masters.rs (memory+PG). |
| MFG-02-009 | - | Master: Workstation Type | M | 4 | `erp_manufacturing` | MFG-01-001, FRM-04-002 | 183 baris controller, 198 baris tes; child: Workstation Cost, Workstation Type Shape |

## MFG-03 Settings

**Kriteria selesai:** Nilai default dan validasi sama dengan Python; dibaca lewat API settings `frappe_core`.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| MFG-03-001 | - | Settings: BOM Update Tool | S | 4 | `erp_manufacturing` | MFG-01-001, FRM-04-002 | 108 baris controller, 105 baris tes |
| MFG-03-002 | selesai | Settings: Manufacturing Settings | S | 4 | `erp_manufacturing` | MFG-01-001, FRM-04-002 | Logika controller Python diport penuh: crates/erp_manufacturing/src/settings.rs; test tests/settings.rs (memory+PG). |

## MFG-04 Logika inti (engine)

**Kriteria selesai:** Fungsi publik diport dengan unit test; untuk perhitungan uang/stok ada golden test yang dibandingkan dengan output Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| MFG-04-001 | - | Port `manufacturing/doctype/production_plan/services/material_request.py` | L | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 1091 baris Python |
| MFG-04-002 | - | Port `manufacturing/doctype/work_order/services/reservation.py` | L | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 1006 baris Python |
| MFG-04-003 | - | Port `manufacturing/doctype/work_order/mapper.py` | L | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 939 baris Python |
| MFG-04-004 | - | Port `manufacturing/page/shop_floor/shop_floor.py` | L | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 868 baris Python |
| MFG-04-005 | - | Port `manufacturing/doctype/work_order/services/required_items.py` | L | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 714 baris Python |
| MFG-04-006 | - | Port `manufacturing/scheduling/plan_adapter.py` | L | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 662 baris Python |
| MFG-04-007 | - | Port `manufacturing/doctype/work_order/services/status.py` | L | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 642 baris Python |
| MFG-04-008 | - | Port `manufacturing/doctype/work_order/services/operations.py` | M | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 564 baris Python |
| MFG-04-009 | - | Port `manufacturing/doctype/production_plan/services/sales_order_planning.py` | M | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 539 baris Python |
| MFG-04-010 | - | Port `manufacturing/doctype/bom/services/operations_cost.py` | M | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 520 baris Python |
| MFG-04-011 | - | Port `manufacturing/doctype/bom_creator/process_formula.py` | M | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 457 baris Python |
| MFG-04-012 | - | Port `manufacturing/doctype/production_plan/services/reservation.py` | M | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 419 baris Python |
| MFG-04-013 | - | Port `manufacturing/page/production_plan_visualizer/production_plan_visualizer.py` | M | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 411 baris Python |
| MFG-04-014 | - | Port `manufacturing/doctype/bom/services/costing.py` | M | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 409 baris Python |
| MFG-04-015 | - | Port `manufacturing/doctype/work_order/services/plant_run/actions.py` | M | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 399 baris Python |
| MFG-04-016 | - | Port `manufacturing/doctype/work_order/services/plant_run/state.py` | M | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 392 baris Python |
| MFG-04-017 | - | Port `manufacturing/doctype/production_plan/services/sub_assembly_queries.py` | M | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 388 baris Python |
| MFG-04-018 | - | Port `manufacturing/doctype/bom_creator/operation_plan.py` | M | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 387 baris Python |
| MFG-04-019 | - | Port `manufacturing/doctype/job_card/mapper.py` | M | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 323 baris Python |
| MFG-04-020 | - | Port `manufacturing/doctype/bom_creator/part_tree_plan.py` | M | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 307 baris Python |
| MFG-04-021 | - | Port `manufacturing/doctype/production_plan/services/bom_explosion.py` | M | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 299 baris Python |
| MFG-04-022 | - | Port `manufacturing/scheduling/engine.py` | M | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 295 baris Python |
| MFG-04-023 | - | Port `manufacturing/doctype/production_plan/services/planning_queries.py` | M | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 293 baris Python |
| MFG-04-024 | - | Port `manufacturing/scheduling/loaders.py` | M | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 272 baris Python |
| MFG-04-025 | - | Port `manufacturing/doctype/bom_update_log/bom_updation_utils.py` | M | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 268 baris Python |
| MFG-04-026 | - | Port `manufacturing/doctype/production_plan/services/work_order_planning.py` | M | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 267 baris Python |
| MFG-04-027 | - | Port `manufacturing/doctype/work_order/services/plant_run/flow.py` | M | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 255 baris Python |
| MFG-04-028 | - | Port `manufacturing/page/plant_builder/plant_builder.py` | M | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 255 baris Python |
| MFG-04-029 | - | Port `manufacturing/doctype/job_card/timer.py` | M | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 252 baris Python |
| MFG-04-030 | - | Port `manufacturing/dashboard_fixtures.py` | M | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 248 baris Python |
| MFG-04-031 | - | Port `manufacturing/doctype/blanket_order/blanket_order_pricing.py` | M | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 243 baris Python |
| MFG-04-032 | - | Port `manufacturing/doctype/work_order/services/plant_run/plan.py` | M | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 239 baris Python |
| MFG-04-033 | - | Port `manufacturing/doctype/production_plan/services/work_order_quantities.py` | M | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 238 baris Python |
| MFG-04-034 | - | Port `manufacturing/doctype/bom/mapper.py` | M | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 225 baris Python |
| MFG-04-035 | - | Port `manufacturing/doctype/production_plan/services/sub_assembly.py` | M | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 201 baris Python |
| MFG-04-036 | - | Port `manufacturing/doctype/bom_creator/material_cost.py` | M | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 197 baris Python |
| MFG-04-037 | - | Port `manufacturing/doctype/bom_creator/part_stages.py` | M | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 191 baris Python |
| MFG-04-038 | - | Port `manufacturing/doctype/bom_creator/step_file.py` | M | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 188 baris Python |
| MFG-04-039 | - | Port `manufacturing/page/bom_browser/bom_browser.py` | M | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 174 baris Python |
| MFG-04-040 | - | Port `manufacturing/doctype/bom_creator/secondary_items.py` | M | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 172 baris Python |
| MFG-04-041 | - | Port `manufacturing/doctype/bom_creator/item_matcher.py` | M | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 170 baris Python |
| MFG-04-042 | - | Port `manufacturing/doctype/work_order/services/plant_run/lot.py` | M | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 164 baris Python |
| MFG-04-043 | - | Port `manufacturing/doctype/bom/services/exploded_items.py` | S | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 138 baris Python |
| MFG-04-044 | - | Port `manufacturing/doctype/bom_creator/bom_plan.py` | S | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 136 baris Python |
| MFG-04-045 | - | Port `manufacturing/doctype/work_order/services/plant_run/picks.py` | S | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 107 baris Python |
| MFG-04-046 | - | Port `manufacturing/scheduling/models.py` | S | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 100 baris Python |
| MFG-04-047 | - | Port `manufacturing/doctype/production_plan/mapper.py` | S | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 83 baris Python |
| MFG-04-048 | - | Port `manufacturing/doctype/bom_creator/bom_csv_file.py` | S | 4 | `erp_manufacturing` | MFG-01-001, TRX-04-001 | 81 baris Python |
| MFG-04-049 | - | Port 10 file utilitas kecil | S | 4 | `erp_manufacturing` | MFG-01-001 | 126 baris Python |

## MFG-05 Dokumen transaksi

**Kriteria selesai:** Siklus Draft -> Submit -> Cancel -> Amend berjalan; posting GL/stok (bila ada) identik dengan Python pada data uji (differential test); status dokumen sumber ikut ter-update; tes Python diport dan lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| MFG-05-001 | - | Transaksi: BOM | XL | 4 | `erp_manufacturing` | MFG-01-001, FRM-04-002, MFG-04-001, MFG-04-002 | 2011 baris controller, 3117 baris tes; child: BOM Explosion Item, BOM Item, BOM Operation, BOM Secondary Item |
| MFG-05-002 | - | Transaksi: BOM Creator | XL | 4 | `erp_manufacturing` | MFG-01-001, FRM-04-002, MFG-04-001, MFG-04-002 | 801 baris controller, 2252 baris tes; child: BOM Creator Item, BOM Creator Material, BOM Creator Operation, BOM Creator Secondary Item |
| MFG-05-003 | - | Transaksi: BOM Update Log | M | 4 | `erp_manufacturing` | MFG-01-001, FRM-04-002, MFG-04-001, MFG-04-002 | 330 baris controller, 338 baris tes; child: BOM Update Batch |
| MFG-05-004 | - | Transaksi: Blanket Order | L | 4 | `erp_manufacturing` | MFG-01-001, FRM-04-002, MFG-04-001, MFG-04-002 | 529 baris controller, 1411 baris tes; update status dokumen sumber; child: Blanket Order Item |
| MFG-05-005 | - | Transaksi: Job Card | XL | 4 | `erp_manufacturing` | MFG-01-001, FRM-04-002, MFG-04-001, MFG-04-002 | 2873 baris controller, 8158 baris tes; child: Job Card Item, Job Card Operation, Job Card Scheduled Time, Job Card Secondary Item, Job Card Time Log |
| MFG-05-006 | - | Transaksi: Production Plan | XL | 4 | `erp_manufacturing` | MFG-01-001, FRM-04-002, MFG-04-001, MFG-04-002 | 867 baris controller, 8079 baris tes; child: Material Request Plan Item, Production Plan Item, Production Plan Item Reference, Production Plan Material Reque... |
| MFG-05-007 | - | Transaksi: Sales Forecast | M | 4 | `erp_manufacturing` | MFG-01-001, FRM-04-002, MFG-04-001, MFG-04-002 | 209 baris controller, 146 baris tes; child: Sales Forecast Item |
| MFG-05-008 | - | Transaksi: Work Order | XL | 4 | `erp_manufacturing` | MFG-01-001, FRM-04-002, MFG-04-001, MFG-04-002 | 1558 baris controller, 13743 baris tes; child: Work Order Additional Item, Work Order Item, Work Order Operation |

## MFG-06 Pemetaan antar dokumen

**Kriteria selesai:** Pemetaan berbasis metadata (dokumen generik), tanpa dependensi crate ke modul sumber; hasil sama dengan `get_mapped_doc` Python untuk data uji.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| MFG-06-001 | - | `make_variant_bom`: BOM -> ? | S | 4 | `erp_manufacturing` | FRM-04-002, MFG-05-001 | Crate ditentukan oleh DocType tujuan; DocType tujuan tidak terbaca otomatis, cek kodenya |
| MFG-06-002 | - | `make_order`: Blanket Order -> ? | S | 4 | `erp_manufacturing` | FRM-04-002, MFG-05-004 | Crate ditentukan oleh DocType tujuan; DocType tujuan tidak terbaca otomatis, cek kodenya |
| MFG-06-003 | - | `make_corrective_job_card`: Job Card -> Job Card | S | 4 | `erp_manufacturing` | FRM-04-002, MFG-05-005 | Crate ditentukan oleh DocType tujuan |
| MFG-06-004 | - | `make_material_request`: Job Card -> Material Request | S | 4 | `erp_manufacturing` | FRM-04-002, MFG-05-005, STK-05-005 | Crate ditentukan oleh DocType tujuan |
| MFG-06-005 | - | `make_stock_entry`: Job Card -> Stock Entry | S | 4 | `erp_manufacturing` | FRM-04-002, MFG-05-005, STK-05-014 | Crate ditentukan oleh DocType tujuan |
| MFG-06-006 | - | `make_subcontracting_po`: Job Card -> Purchase Order | S | 4 | `erp_manufacturing` | FRM-04-002, MFG-05-005, BUY-05-001 | Crate ditentukan oleh DocType tujuan |
| MFG-06-007 | - | `create_mps`: Sales Forecast -> Master Production Schedule | S | 4 | `erp_manufacturing` | FRM-04-002, MFG-05-007, MFG-02-002 | Crate ditentukan oleh DocType tujuan |
| MFG-06-008 | - | `create_pick_list`: Work Order -> ? | S | 4 | `erp_manufacturing` | FRM-04-002, MFG-05-008 | Crate ditentukan oleh DocType tujuan; DocType tujuan tidak terbaca otomatis, cek kodenya |
| MFG-06-009 | - | `make_material_request`: Work Order -> ? | S | 4 | `erp_manufacturing` | FRM-04-002, MFG-05-008 | Crate ditentukan oleh DocType tujuan; DocType tujuan tidak terbaca otomatis, cek kodenya |

## MFG-07 Laporan

**Kriteria selesai:** Filter, kolom, dan total sama dengan laporan Python pada data uji yang sama.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| MFG-07-001 | - | Laporan (Script Report): BOM Explorer | M | 4 | `erp_manufacturing` | FRM-08-001, MFG-05-001 | 110 baris Python, 14 baris JS filter; DocType acuan: BOM |
| MFG-07-002 | - | Laporan (Script Report): BOM Operations Time | M | 4 | `erp_manufacturing` | FRM-08-001, MFG-05-001 | 147 baris Python, 41 baris JS filter; DocType acuan: BOM |
| MFG-07-003 | - | Laporan (Script Report): BOM Stock Analysis | M | 4 | `erp_manufacturing` | FRM-08-001, MFG-05-001 | 378 baris Python, 76 baris JS filter; DocType acuan: BOM |
| MFG-07-004 | - | Laporan (Script Report): BOM Variance Report | M | 4 | `erp_manufacturing` | FRM-08-001, STK-05-014 | 169 baris Python, 28 baris JS filter; DocType acuan: Stock Entry |
| MFG-07-005 | - | Laporan (Query Report): Completed Work Orders | S | 4 | `erp_manufacturing` | FRM-08-001, MFG-05-008 | 0 baris Python, 0 baris JS filter; DocType acuan: Work Order |
| MFG-07-006 | - | Laporan (Script Report): Cost of Poor Quality Report | M | 4 | `erp_manufacturing` | FRM-08-001, MFG-05-005 | 218 baris Python, 106 baris JS filter; DocType acuan: Job Card |
| MFG-07-007 | - | Laporan (Script Report): Downtime Analysis | S | 4 | `erp_manufacturing` | FRM-08-001, MFG-02-001 | 103 baris Python, 29 baris JS filter; DocType acuan: Downtime Entry |
| MFG-07-008 | - | Laporan (Script Report): Exponential Smoothing Forecasting | M | 4 | `erp_manufacturing` | FRM-08-001, SEL-05-005 | 278 baris Python, 103 baris JS filter; DocType acuan: Sales Order |
| MFG-07-009 | - | Laporan (Query Report): Issued Items Against Work Order | S | 4 | `erp_manufacturing` | FRM-08-001, MFG-05-008 | 0 baris Python, 0 baris JS filter; DocType acuan: Work Order |
| MFG-07-010 | - | Laporan (Script Report): Job Card Summary | M | 4 | `erp_manufacturing` | FRM-08-001, MFG-05-005 | 189 baris Python, 86 baris JS filter; DocType acuan: Job Card |
| MFG-07-011 | - | Laporan (Script Report): Material Requirements Planning Report | XL | 4 | `erp_manufacturing` | FRM-08-001, MFG-02-002 | 1697 baris Python, 285 baris JS filter; DocType acuan: Master Production Schedule |
| MFG-07-012 | - | Laporan (Query Report): Open Work Orders | S | 4 | `erp_manufacturing` | FRM-08-001, MFG-05-008 | 0 baris Python, 0 baris JS filter; DocType acuan: Work Order |
| MFG-07-013 | - | Laporan (Script Report): Process Loss Report | M | 4 | `erp_manufacturing` | FRM-08-001, MFG-05-008 | 159 baris Python, 43 baris JS filter; DocType acuan: Work Order |
| MFG-07-014 | - | Laporan (Script Report): Production Analytics | S | 4 | `erp_manufacturing` | FRM-08-001, MFG-05-008 | 121 baris Python, 42 baris JS filter; DocType acuan: Work Order |
| MFG-07-015 | - | Laporan (Script Report): Production Plan Summary | M | 4 | `erp_manufacturing` | FRM-08-001, MFG-05-006 | 218 baris Python, 52 baris JS filter; DocType acuan: Production Plan |
| MFG-07-016 | - | Laporan (Script Report): Production Planning Report | M | 4 | `erp_manufacturing` | FRM-08-001, MFG-05-008 | 478 baris Python, 114 baris JS filter; DocType acuan: Work Order |
| MFG-07-017 | - | Laporan (Script Report): Quality Inspection Summary | M | 4 | `erp_manufacturing` | FRM-08-001, STK-05-009 | 135 baris Python, 39 baris JS filter; DocType acuan: Quality Inspection |
| MFG-07-018 | - | Laporan (Script Report): Work Order Consumed Materials | M | 4 | `erp_manufacturing` | FRM-08-001, MFG-05-008 | 138 baris Python, 69 baris JS filter; DocType acuan: Work Order |
| MFG-07-019 | - | Laporan (Script Report): Work Order Stock Report | M | 4 | `erp_manufacturing` | FRM-08-001, MFG-05-008 | 312 baris Python, 24 baris JS filter; DocType acuan: Work Order |
| MFG-07-020 | - | Laporan (Script Report): Work Order Summary | M | 4 | `erp_manufacturing` | FRM-08-001, MFG-05-008 | 354 baris Python, 73 baris JS filter; DocType acuan: Work Order |
| MFG-07-021 | - | Laporan (Query Report): Work Orders in Progress | S | 4 | `erp_manufacturing` | FRM-08-001, MFG-05-008 | 0 baris Python, 0 baris JS filter; DocType acuan: Work Order |

## MFG-08 Job terjadwal dan event

**Kriteria selesai:** Terdaftar di scheduler/event bus `frappe_core`; idempoten bila diulang; dicatat di log job.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| MFG-08-001 | - | Job cron 0/15 * * * *: `erpnext.manufacturing.doctype.bom_update_log.bom_update_log.resume_bom_cost_update_jobs` | S | 4 | `erp_manufacturing` | FRM-07-002 | - |
| MFG-08-002 | - | Job daily_maintenance: `erpnext.manufacturing.doctype.bom_update_tool.bom_update_tool.auto_update_latest_price_in_all_boms` | S | 4 | `erp_manufacturing` | FRM-07-002 | - |

## MFG-09 Endpoint API

**Kriteria selesai:** Kontrak request/response terdokumentasi; permission dicek; tes API lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| MFG-09-001 | - | Endpoint API di `manufacturing/doctype/blanket_order/blanket_order.py` (2) | S | 4 | `erp_manufacturing` | FRM-06-002 | apply_price_list, update_status |
| MFG-09-002 | - | Endpoint API di `manufacturing/doctype/bom/bom.py` (7) | M | 4 | `erp_manufacturing` | FRM-06-002 | add_materials_from_bom, add_raw_materials, get_bom_items, get_bom_material_detail, get_routing, get_secondary_item_valuation_rate, update_cost |
| MFG-09-003 | - | Endpoint API di `manufacturing/doctype/bom/mapper.py` (3) | S | 4 | `erp_manufacturing` | FRM-06-002 | get_bom_diff, get_children, item_query |
| MFG-09-004 | - | Endpoint API di `manufacturing/doctype/bom_creator/bom_creator.py` (6) | S | 4 | `erp_manufacturing` | FRM-06-002 | create_items, enqueue_create_boms, get_bom_tree, get_revision_changes, get_suggested_items, make_new_revision |
| MFG-09-005 | - | Endpoint API di `manufacturing/doctype/bom_update_tool/bom_update_tool.py` (2) | S | 4 | `erp_manufacturing` | FRM-06-002 | enqueue_replace_bom, enqueue_update_cost |
| MFG-09-006 | - | Endpoint API di `manufacturing/doctype/job_card/job_card.py` (11) | M | 4 | `erp_manufacturing` | FRM-06-002 | complete_job_card, get_job_details, get_material_shortages, get_operation_details, get_operations, get_required_items, make_stock_entry_for_semi_fg_item, mak... |
| MFG-09-007 | - | Endpoint API di `manufacturing/doctype/job_card/mapper.py` (1) | S | 4 | `erp_manufacturing` | FRM-06-002 | make_stock_return_entry |
| MFG-09-008 | - | Endpoint API di `manufacturing/doctype/job_card/timer.py` (2) | S | 4 | `erp_manufacturing` | FRM-06-002 | get_job_card_timer, get_work_order_job_cards |
| MFG-09-009 | - | Endpoint API di `manufacturing/doctype/manufacturing_settings/manufacturing_settings.py` (1) | S | 4 | `erp_manufacturing` | FRM-06-002 | is_material_consumption_enabled |
| MFG-09-010 | - | Endpoint API di `manufacturing/doctype/master_production_schedule/master_production_schedule.py` (4) | S | 4 | `erp_manufacturing` | FRM-06-002 | fetch_materials_requests, fetch_sales_orders, get_actual_demand, get_mps_details |
| MFG-09-011 | - | Endpoint API di `manufacturing/doctype/plant_floor/plant_floor.py` (2) | S | 4 | `erp_manufacturing` | FRM-06-002 | get_stock_summary, make_stock_entry |
| MFG-09-012 | - | Endpoint API di `manufacturing/doctype/production_plan/mapper.py` (2) | S | 4 | `erp_manufacturing` | FRM-06-002 | get_so_details, sales_order_query |
| MFG-09-013 | - | Endpoint API di `manufacturing/doctype/production_plan/production_plan.py` (9) | M | 4 | `erp_manufacturing` | FRM-06-002 | combine_so_items, get_items, get_open_sales_orders, get_pending_material_requests, get_sub_assembly_items, make_material_request, make_work_order, set_status... |
| MFG-09-014 | - | Endpoint API di `manufacturing/doctype/production_plan/services/material_request.py` (2) | S | 4 | `erp_manufacturing` | FRM-06-002 | download_raw_materials, get_items_for_material_requests |
| MFG-09-015 | - | Endpoint API di `manufacturing/doctype/production_plan/services/planning_queries.py` (3) | S | 4 | `erp_manufacturing` | FRM-06-002 | get_bin_details, get_item_data, get_pooled_bin_details |
| MFG-09-016 | - | Endpoint API di `manufacturing/doctype/production_plan/services/reservation.py` (2) | S | 4 | `erp_manufacturing` | FRM-06-002 | cancel_stock_reservation_entries, make_stock_reservation_entries |
| MFG-09-017 | - | Endpoint API di `manufacturing/doctype/routing/routing.py` (1) | S | 4 | `erp_manufacturing` | FRM-06-002 | get_operations |
| MFG-09-018 | - | Endpoint API di `manufacturing/doctype/sales_forecast/sales_forecast.py` (1) | S | 4 | `erp_manufacturing` | FRM-06-002 | generate_demand |
| MFG-09-019 | - | Endpoint API di `manufacturing/doctype/work_order/mapper.py` (8) | M | 4 | `erp_manufacturing` | FRM-06-002 | check_if_scrap_warehouse_mandatory, get_fg_conversion_details, get_item_details, make_fg_conversion_entry, make_job_card, make_stock_entry, make_stock_return... |
| MFG-09-020 | - | Endpoint API di `manufacturing/doctype/work_order/services/reservation.py` (2) | S | 4 | `erp_manufacturing` | FRM-06-002 | cancel_stock_reservation_entries, make_stock_reservation_entries |
| MFG-09-021 | - | Endpoint API di `manufacturing/doctype/work_order/work_order.py` (9) | M | 4 | `erp_manufacturing` | FRM-06-002 | close_work_order, get_bom_operations, get_default_warehouse, get_disassembly_available_qty, get_items_and_operations_from_bom, make_bom, query_sales_order, s... |
| MFG-09-022 | - | Endpoint API di `manufacturing/doctype/workstation/workstation.py` (8) | M | 4 | `erp_manufacturing` | FRM-06-002 | complete_job, get_default_holiday_list, get_raw_materials, get_workstations, set_data_based_on_workstation_type, start_job, update_job_card, validate_job_card |
| MFG-09-023 | - | Endpoint API di `manufacturing/doctype/workstation_type/workstation_type.py` (1) | S | 4 | `erp_manufacturing` | FRM-06-002 | copy_preset_shapes |
| MFG-09-024 | - | Endpoint API di `manufacturing/page/bom_browser/bom_browser.py` (1) | S | 4 | `erp_manufacturing` | FRM-06-002 | get_bom_tree |
| MFG-09-025 | - | Endpoint API di `manufacturing/page/plant_builder/plant_builder.py` (17) | M | 4 | `erp_manufacturing` | FRM-06-002 | change_run_workstation, check_design, consume_materials, get_machine_catalog, get_machine_design, get_run, get_serial_batch_options, pause_run, preview_lot, ... |
| MFG-09-026 | - | Endpoint API di `manufacturing/page/production_plan_visualizer/production_plan_visualizer.py` (1) | S | 4 | `erp_manufacturing` | FRM-06-002 | get_plan_overview |
| MFG-09-027 | - | Endpoint API di `manufacturing/page/shop_floor/shop_floor.py` (9) | M | 4 | `erp_manufacturing` | FRM-06-002 | complete_and_submit, get_data, get_quality_inspection_checklist, get_shop_floor_context, get_work_orders, make_manufacture_stock_entry, save_and_continue, su... |
| MFG-09-028 | - | Endpoint API di `manufacturing/report/bom_variance_report/bom_variance_report.py` (1) | S | 4 | `erp_manufacturing` | FRM-06-002 | get_work_orders |
| MFG-09-029 | - | Endpoint API di `manufacturing/report/material_requirements_planning_report/material_requirements_planning_report.py` (1) | S | 4 | `erp_manufacturing` | FRM-06-002 | make_order |
| MFG-09-030 | - | Endpoint API di `manufacturing/scheduling/plan_adapter.py` (2) | S | 4 | `erp_manufacturing` | FRM-06-002 | apply_schedule, get_schedule_preview |

## MFG-10 UI (bergantung keputusan frontend)

**Kriteria selesai:** Form/list berfungsi setara dengan JS lama sesuai keputusan frontend.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| MFG-10-001 | - | UI form/list: BOM | XL | 4 | `erp_manufacturing` | FRM-01-003 | 1684 baris JS |
| MFG-10-002 | - | UI form/list: BOM Creator | M | 4 | `erp_manufacturing` | FRM-01-003 | 471 baris JS |
| MFG-10-003 | - | UI form/list: BOM Update Log | S | 4 | `erp_manufacturing` | FRM-01-003 | 35 baris JS |
| MFG-10-004 | - | UI form/list: BOM Update Tool | S | 4 | `erp_manufacturing` | FRM-01-003 | 88 baris JS |
| MFG-10-005 | - | UI form/list: Blanket Order | M | 4 | `erp_manufacturing` | FRM-01-003 | 330 baris JS |
| MFG-10-006 | - | UI form/list: Downtime Entry | S | 4 | `erp_manufacturing` | FRM-01-003 | 7 baris JS |
| MFG-10-007 | - | UI form/list: Job Card | L | 4 | `erp_manufacturing` | FRM-01-003 | 1266 baris JS |
| MFG-10-008 | - | UI form/list: Manufacturing Settings | S | 4 | `erp_manufacturing` | FRM-01-003 | 37 baris JS |
| MFG-10-009 | - | UI form/list: Master Production Schedule | M | 4 | `erp_manufacturing` | FRM-01-003 | 213 baris JS |
| MFG-10-010 | - | UI form/list: Operation | S | 4 | `erp_manufacturing` | FRM-01-003 | 34 baris JS |
| MFG-10-011 | - | UI form/list: Plant Floor | M | 4 | `erp_manufacturing` | FRM-01-003 | 317 baris JS |
| MFG-10-012 | - | UI form/list: Production Plan | L | 4 | `erp_manufacturing` | FRM-01-003 | 1180 baris JS |
| MFG-10-013 | - | UI form/list: Production Plan Schedule | S | 4 | `erp_manufacturing` | FRM-01-003 | 34 baris JS |
| MFG-10-014 | - | UI form/list: Routing | S | 4 | `erp_manufacturing` | FRM-01-003 | 88 baris JS |
| MFG-10-015 | - | UI form/list: Sales Forecast | S | 4 | `erp_manufacturing` | FRM-01-003 | 67 baris JS |
| MFG-10-016 | - | UI form/list: Work Order | XL | 4 | `erp_manufacturing` | FRM-01-003 | 2202 baris JS |
| MFG-10-017 | - | UI form/list: Workstation | S | 4 | `erp_manufacturing` | FRM-01-003 | 94 baris JS |
| MFG-10-018 | - | UI form/list: Workstation Operating Component | S | 4 | `erp_manufacturing` | FRM-01-003 | 13 baris JS |
| MFG-10-019 | - | UI form/list: Workstation Type | S | 4 | `erp_manufacturing` | FRM-01-003 | 30 baris JS |

## MFG-11 Uji integrasi dan penerimaan modul

**Kriteria selesai:** Alur bisnis utama modul berjalan ujung ke ujung di Rust dan hasilnya cocok dengan ERPNext Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| MFG-11-001 | - | Uji alur ujung ke ujung modul Manufacturing (differential test vs ERPNext Python) | L | 4 | `erp_manufacturing` | MFG-05-001, MFG-05-002, MFG-05-003, MFG-06-001, MFG-06-002, MFG-06-003, FRM-11-001 | - |
