# 12. Maintenance

**Crate Rust:** `erp_maintenance`  
**Folder sumber:** `erpnext/maintenance/`  
**Kompleksitas rewrite:** Rendah

## Fungsi

Pemeliharaan purna jual: Maintenance Schedule dan Maintenance Visit untuk item yang dijual ke pelanggan.

## Ukuran

| Metrik | Nilai |
|---|---|
| DocType | 5 (3 child table) |
| DocType submittable | 2 |
| Laporan | 1 |
| Python (non-tes) | 1,181 baris |
| Python tes | 904 baris |
| JS/TS/Vue | 298 baris |
| Endpoint API (@frappe.whitelist) | 6 |

## Alur bisnis utama

- Sales Order -> Maintenance Schedule -> Maintenance Visit.

## DocType

Tipe: **T** transaksi (submittable: Draft -> Submitted -> Cancelled), **M** master, **S** settings/single, **P** pohon.

| DocType | Tipe | Field | Baris .py | Child table | Crate |
|---|---|---|---|---|---|
| Maintenance Schedule | T | 24 | 673 | Maintenance Schedule Detail, Maintenance Schedule Item | `erp_maintenance` |
| Maintenance Visit | T | 32 | 414 | Maintenance Visit Purpose | `erp_maintenance` |

## Laporan

- **Query Report** (1): Maintenance Schedules

## Ketergantungan

- **Import Python ke modul lain** (jumlah baris import): stock (4), utilities (2), setup (1)
- **Field Link/Table ke DocType modul lain**: Setup (9), frappe/core (5), Stock (5), Selling (3)
- **Dependensi crate yang diusulkan**: erp_setup, erp_stock_core, frappe_core

## File inti yang harus dipelajari

- `erpnext/maintenance/doctype/maintenance_schedule/maintenance_schedule.py`

Controller DocType terbesar: Maintenance Schedule (673 baris), Maintenance Visit (414 baris), Maintenance Schedule Item (33 baris), Maintenance Visit Purpose (31 baris), Maintenance Schedule Detail (30 baris).

## Catatan untuk rewrite Rust

- Kecil dan terisolasi. Bisa dikerjakan kapan saja setelah Stock core.
