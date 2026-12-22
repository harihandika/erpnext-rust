# 07. Projects

**Crate Rust:** `erp_projects`  
**Folder sumber:** `erpnext/projects/`  
**Kompleksitas rewrite:** Sedang

## Fungsi

Proyek: Project, Task (pohon), Timesheet, Activity Type/Cost, Project Template, Project Update.

## Ukuran

| Metrik | Nilai |
|---|---|
| DocType | 15 (5 child table) |
| DocType submittable | 2 |
| Laporan | 5 |
| Python (non-tes) | 6,423 baris |
| Python tes | 5,849 baris |
| JS/TS/Vue | 2,112 baris |
| Endpoint API (@frappe.whitelist) | 31 |

## Alur bisnis utama

- Project Template -> Project + Task.
- Timesheet -> Sales Invoice (penagihan jam kerja); biaya proyek dikumpulkan dari Timesheet, Purchase Invoice, Expense.
- Persentase progres proyek dihitung dari Task.

## DocType

Tipe: **T** transaksi (submittable: Draft -> Submitted -> Cancelled), **M** master, **S** settings/single, **P** pohon.

| DocType | Tipe | Field | Baris .py | Child table | Crate |
|---|---|---|---|---|---|
| Project Update | T | 9 | 35 | Project User | `erp_projects` |
| Timesheet | T | 37 | 849 | Timesheet Detail | `erp_projects` |
| Activity Cost | M | 10 | 70 | - | `erp_projects` |
| Activity Type | M | 5 | 23 | - | `erp_projects` |
| Project | M | 71 | 1134 | Project User | `erp_projects` |
| Project Template | M | 3 | 80 | Project Template Task | `erp_projects` |
| Project Type | M | 2 | 25 | - | `erp_projects` |
| Task | M P | 51 | 754 | Task Depends On | `erp_projects` |
| Task Type | M | 2 | 22 | - | `erp_projects` |
| Projects Settings | S | 4 | 22 | - | `erp_projects` |

Child table tanpa induk di modul mana pun (mungkin dipakai lewat kode atau sudah usang): Dependent Task.

## Laporan

- **Script Report** (5): Daily Timesheet Summary, Delayed Tasks Summary, Project Summary, Project wise Stock Tracking, Timesheet Billing Summary

## Ketergantungan

- **Import Python ke modul lain** (jumlah baris import): accounts (5), controllers (3), setup (2), deprecation_dumpster (1), utilities (1), stock (1)
- **Field Link/Table ke DocType modul lain**: Setup (10), frappe/core (4), Accounts (3), Selling (3), Support (1)
- **Dependensi crate yang diusulkan**: erp_accounts_core, erp_party, erp_setup, frappe_core

## File inti yang harus dipelajari

- `erpnext/projects/doctype/project/project.py`
- `erpnext/projects/doctype/timesheet/timesheet.py`
- `erpnext/projects/doctype/task/task.py`

Controller DocType terbesar: Project (1134 baris), Timesheet (849 baris), Task (754 baris), Timesheet Detail (162 baris), Project Template (80 baris), Activity Cost (70 baris), Project Update (35 baris), Project User (29 baris).

## Catatan untuk rewrite Rust

- Ketergantungan rendah. Kandidat baik untuk modul kedua setelah pilot.
- Project dirujuk oleh banyak dokumen lain (Stock 10 link, Accounts 27 link) sebagai dimensi. Field 'project' perlu tersedia sebagai referensi lemah (string ID).
