# 13. Quality Management

**Crate Rust:** `erp_quality`  
**Folder sumber:** `erpnext/quality_management/`  
**Kompleksitas rewrite:** Rendah

## Fungsi

Manajemen mutu (ISO-style): Quality Goal, Quality Procedure (pohon), Quality Review, Quality Action, Quality Feedback, Quality Meeting, Non Conformance.

## Ukuran

| Metrik | Nilai |
|---|---|
| DocType | 16 (8 child table) |
| DocType submittable | 0 |
| Laporan | 1 |
| Python (non-tes) | 777 baris |
| Python tes | 509 baris |
| JS/TS/Vue | 139 baris |
| Endpoint API (@frappe.whitelist) | 3 |

## Alur bisnis utama

- Quality Goal dimonitor lewat Quality Review terjadwal; temuan menjadi Quality Action / Non Conformance.

## DocType

Tipe: **T** transaksi (submittable: Draft -> Submitted -> Cancelled), **M** master, **S** settings/single, **P** pohon.

| DocType | Tipe | Field | Baris .py | Child table | Crate |
|---|---|---|---|---|---|
| Non Conformance | M | 10 | 28 | - | `erp_quality` |
| Quality Action | M | 10 | 33 | Quality Action Resolution | `erp_quality` |
| Quality Feedback | M | 6 | 67 | Quality Feedback Parameter | `erp_quality` |
| Quality Feedback Template | M | 3 | 33 | Quality Feedback Template Parameter | `erp_quality` |
| Quality Goal | M | 8 | 61 | Quality Goal Objective | `erp_quality` |
| Quality Meeting | M | 6 | 29 | Quality Meeting Agenda, Quality Meeting Minutes | `erp_quality` |
| Quality Procedure | M P | 11 | 171 | Quality Procedure Process | `erp_quality` |
| Quality Review | M | 9 | 112 | Quality Review Objective | `erp_quality` |

## Laporan

- **Script Report** (1): Review

## Ketergantungan

- **Import Python ke modul lain** (jumlah baris import): tidak ada
- **Field Link/Table ke DocType modul lain**: frappe/core (2), Setup (2)
- **Dependensi crate yang diusulkan**: frappe_core

## File inti yang harus dipelajari

- `erpnext/quality_management/doctype/quality_procedure/quality_procedure.py`

Controller DocType terbesar: Quality Procedure (171 baris), Quality Review (112 baris), Quality Feedback (67 baris), Quality Goal (61 baris), Quality Action (33 baris), Quality Feedback Template (33 baris), Quality Meeting (29 baris), Non Conformance (28 baris).

## Catatan untuk rewrite Rust

- Hampir murni CRUD, tanpa import ke modul ERPNext lain. Pilot terbaik untuk menguji frappe_core (metadata, CRUD, tree, permission, API).
