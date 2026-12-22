# 06. Manufacturing

**Crate Rust:** `erp_manufacturing`  
**Folder sumber:** `erpnext/manufacturing/`  
**Kompleksitas rewrite:** Tinggi

## Fungsi

Produksi: BOM, Work Order, Job Card, Production Plan, Routing, Operation, Workstation, BOM Creator, Blanket Order, Master Production Schedule, Sales Forecast, Plant Floor, Downtime Entry.

## Ukuran

| Metrik | Nilai |
|---|---|
| DocType | 53 (34 child table) |
| DocType submittable | 8 |
| Laporan | 21 |
| Python (non-tes) | 35,038 baris |
| Python tes | 44,924 baris |
| JS/TS/Vue | 11,510 baris |
| Endpoint API (@frappe.whitelist) | 130 |

## Alur bisnis utama

- Sales Order / Material Request -> Production Plan -> Work Order + Material Request.
- Work Order -> Stock Entry (Material Transfer for Manufacture, Manufacture) dan Job Card per operasi.
- BOM Update Tool/Log mengganti BOM dan memperbarui biaya secara massal di latar belakang.

## DocType

Tipe: **T** transaksi (submittable: Draft -> Submitted -> Cancelled), **M** master, **S** settings/single, **P** pohon.

| DocType | Tipe | Field | Baris .py | Child table | Crate |
|---|---|---|---|---|---|
| BOM | T | 96 | 2011 | BOM Explosion Item, BOM Item, BOM Operation, BOM Secondary Item | `erp_manufacturing` |
| BOM Creator | T | 51 | 801 | BOM Creator Item, BOM Creator Material, BOM Creator Operation, BOM Creator Secondary Item | `erp_manufacturing` |
| BOM Update Log | T | 11 | 330 | BOM Update Batch | `erp_manufacturing` |
| Blanket Order | T | 27 | 529 | Blanket Order Item | `erp_manufacturing` |
| Job Card | T | 94 | 2873 | Job Card Item, Job Card Operation, Job Card Scheduled Time, Job Card Secondary Item, Job Card Time Log | `erp_manufacturing` |
| Production Plan | T | 65 | 867 | Material Request Plan Item, Production Plan Item, Production Plan Item Reference, Production Plan Material Request, Production Plan Material Request Warehouse, Production Plan Sales Order, Production Plan Sub Assembly Item | `erp_manufacturing` |
| Sales Forecast | T | 20 | 209 | Sales Forecast Item | `erp_manufacturing` |
| Work Order | T | 91 | 1558 | Work Order Additional Item, Work Order Item, Work Order Operation | `erp_manufacturing` |
| Downtime Entry | M | 11 | 69 | - | `erp_manufacturing` |
| Master Production Schedule | M | 27 | 587 | Master Production Schedule Item, Production Plan Material Request, Production Plan Sales Order | `erp_manufacturing` |
| Operation | M | 14 | 58 | Sub Operation | `erp_manufacturing` |
| Plant Floor | M | 9 | 161 | - | `erp_manufacturing` |
| Production Plan Schedule | M | 19 | 156 | - | `erp_manufacturing` |
| Routing | M | 3 | 124 | BOM Operation | `erp_manufacturing` |
| Workstation | M | 28 | 535 | Workstation Cost, Workstation Working Hour | `erp_manufacturing` |
| Workstation Operating Component | M | 3 | 65 | Workstation Operating Component Account | `erp_manufacturing` |
| Workstation Type | M | 10 | 183 | Workstation Cost, Workstation Type Shape | `erp_manufacturing` |
| BOM Update Tool | S | 6 | 108 | - | `erp_manufacturing` |
| Manufacturing Settings | S | 38 | 102 | - | `erp_manufacturing` |

Child table tanpa induk di modul mana pun (mungkin dipakai lewat kode atau sudah usang): BOM Website Item, BOM Website Operation.

## Laporan

- **Query Report** (4): Completed Work Orders, Issued Items Against Work Order, Open Work Orders, Work Orders in Progress
- **Script Report** (17): BOM Explorer, BOM Operations Time, BOM Stock Analysis, BOM Variance Report, Cost of Poor Quality Report, Downtime Analysis, Exponential Smoothing Forecasting, Job Card Summary, Material Requirements Planning Report, Process Loss Report, Production Analytics, Production Plan Summary, Production Planning Report, Quality Inspection Summary, Work Order Consumed Materials, Work Order Stock Report, Work Order Summary

## Ketergantungan

- **Import Python ke modul lain** (jumlah baris import): stock (65), accounts (19), setup (7), utilities (7), controllers (4), selling (2), subcontracting (2), deprecation_dumpster (1), support (1), buying (1)
- **Field Link/Table ke DocType modul lain**: Stock (59), Setup (38), Selling (9), Buying (5), Projects (5), frappe/core (4), Accounts (1), Subcontracting (1)
- **Dependensi crate yang diusulkan**: erp_accounts_core, erp_setup, erp_stock, erp_stock_core, erp_transactions, frappe_core

## File inti yang harus dipelajari

- `erpnext/manufacturing/doctype/bom/bom.py`
- `erpnext/manufacturing/doctype/work_order/work_order.py`
- `erpnext/manufacturing/doctype/job_card/job_card.py`
- `erpnext/manufacturing/doctype/production_plan/production_plan.py`

Controller DocType terbesar: Job Card (2873 baris), BOM (2011 baris), Work Order (1558 baris), Production Plan (867 baris), BOM Creator (801 baris), Master Production Schedule (587 baris), Workstation (535 baris), Blanket Order (529 baris).

## Catatan untuk rewrite Rust

- Sangat bergantung pada Stock (65 import). Bangun setelah erp_stock stabil.
- Explode BOM bertingkat bersifat rekursif dan bisa besar. Pakai iterasi dengan deteksi siklus.
- Job Card punya logika waktu (time logs, kapasitas workstation) yang cocok dimodelkan sebagai tipe domain terpisah.
