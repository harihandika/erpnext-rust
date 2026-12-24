# M07. Projects

Analisis modul: [../modules/07-projects.md](../modules/07-projects.md).  
Crate: `erp_projects` (fase 4).  
Butuh crate lain selesai lebih dulu: `frappe_core`, `erp_accounts_core`, `erp_setup`, `erp_party`.

**Jumlah tugas:** 52  
**Selesai:** 12 tugas, 14 dari 124 poin  
**Total poin relatif:** 124  
**Sebaran ukuran:** S 32, M 16, L 3, XL 1

| Paket | Nama | Tugas | Poin |
|---|---|---|---|
| PRJ-01 | Model dan skema | 1 | 3 |
| PRJ-02 | Master data | 7 | 33 |
| PRJ-03 | Settings | 1 | 1 |
| PRJ-04 | Logika inti (engine) | 11 | 23 |
| PRJ-05 | Dokumen transaksi | 2 | 9 |
| PRJ-06 | Pemetaan antar dokumen | 1 | 1 |
| PRJ-07 | Laporan | 5 | 13 |
| PRJ-08 | Job terjadwal dan event | 6 | 6 |
| PRJ-09 | Endpoint API | 8 | 12 |
| PRJ-10 | UI (bergantung keputusan frontend) | 9 | 20 |
| PRJ-11 | Uji integrasi dan penerimaan modul | 1 | 3 |

## PRJ-01 Model dan skema

**Kriteria selesai:** Struct Rust dibangkitkan dari JSON DocType (termasuk child table); tabel kompatibel dengan skema `tab<DocType>`; round-trip baca/tulis lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| PRJ-01-001 | selesai | Model 15 DocType (5 child table) untuk `erp_projects` | M | 4 | `erp_projects` | FRM-02-002, FRM-03-002 | Struct dibangkitkan di crates/erp_projects/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |

## PRJ-02 Master data

**Kriteria selesai:** Validasi, naming, default, dan permission sama dengan Python; hook controller diport; tes Python DocType ini diport dan lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| PRJ-02-001 | selesai | Master: Activity Cost | S | 4 | `erp_projects` | PRJ-01-001, FRM-04-002 | Logika controller Python diport penuh: crates/erp_projects/src/masters.rs; test tests/masters.rs (memory+PG). |
| PRJ-02-002 | selesai | Master: Activity Type | S | 4 | `erp_projects` | PRJ-01-001, FRM-04-002 | Tanpa logika di Python; penamaan, field wajib, baca, hapus diuji: crates/erp_projects/tests/plain.rs (memory+PG). |
| PRJ-02-003 | dikerjakan | Master: Project | XL | 4 | `erp_projects` | PRJ-01-001, FRM-04-002 | 24 Des 2026 (sesi crm-projects): Project, biaya, DocShare pengguna. Belum: email, `onload`, portal. |
| PRJ-02-004 | selesai | Master: Project Template | S | 4 | `erp_projects` | PRJ-01-001, FRM-04-002 | Logika controller Python diport penuh: crates/erp_projects/src/masters.rs; test tests/masters.rs (memory+PG). |
| PRJ-02-005 | selesai | Master: Project Type | S | 4 | `erp_projects` | PRJ-01-001, FRM-04-002 | Logika controller Python diport penuh: crates/erp_projects/src/masters.rs; test tests/masters.rs (memory+PG). |
| PRJ-02-006 | dikerjakan | Master (pohon): Task | L | 4 | `erp_projects` | PRJ-01-001, FRM-04-002, FRM-03-005 | 24 Des 2026 (sesi crm-projects): Task. Belum: izin Web Form. |
| PRJ-02-007 | selesai | Master: Task Type | S | 4 | `erp_projects` | PRJ-01-001, FRM-04-002 | Tanpa logika di Python; penamaan, field wajib, baca, hapus diuji: crates/erp_projects/tests/plain.rs (memory+PG). |

## PRJ-03 Settings

**Kriteria selesai:** Nilai default dan validasi sama dengan Python; dibaca lewat API settings `frappe_core`.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| PRJ-03-001 | selesai | Settings: Projects Settings | S | 4 | `erp_projects` | PRJ-01-001, FRM-04-002 | Tanpa logika di Python; simpan dan baca diuji: crates/erp_projects/tests/settings.rs (memory+PG). |

## PRJ-04 Logika inti (engine)

**Kriteria selesai:** Fungsi publik diport dengan unit test; untuk perhitungan uang/stok ada golden test yang dibandingkan dengan output Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| PRJ-04-001 | dikerjakan | Port `projects/doctype/project/project_overview.py` | M | 4 | `erp_projects` | PRJ-01-001, TRX-04-001 | 24 Des 2026 (sesi crm-projects): Costing dan overview diport; baru diuji lewat panggilan endpoint, belum dengan Sales/Purchase Invoice dan stok. |
| PRJ-04-002 | - | Port `projects/doctype/project/costing/accounts.py` | M | 4 | `erp_projects` | PRJ-01-001, TRX-04-001 | 362 baris Python |
| PRJ-04-003 | - | Port `projects/doctype/project/costing/queries.py` | M | 4 | `erp_projects` | PRJ-01-001, TRX-04-001 | 315 baris Python |
| PRJ-04-004 | - | Port `projects/doctype/project/costing/project_costing.py` | M | 4 | `erp_projects` | PRJ-01-001, TRX-04-001 | 305 baris Python |
| PRJ-04-005 | - | Port `projects/doctype/project/costing/project_budgets.py` | M | 4 | `erp_projects` | PRJ-01-001, TRX-04-001 | 216 baris Python |
| PRJ-04-006 | - | Port `projects/doctype/project/project_overview_progress.py` | M | 4 | `erp_projects` | PRJ-01-001, TRX-04-001 | 199 baris Python |
| PRJ-04-007 | - | Port `projects/doctype/project/costing/budgets.py` | S | 4 | `erp_projects` | PRJ-01-001, TRX-04-001 | 142 baris Python |
| PRJ-04-008 | - | Port `projects/doctype/project/project_overview_breakdown.py` | S | 4 | `erp_projects` | PRJ-01-001, TRX-04-001 | 133 baris Python |
| PRJ-04-009 | - | Port `projects/doctype/project/costing/billing.py` | S | 4 | `erp_projects` | PRJ-01-001, TRX-04-001 | 112 baris Python |
| PRJ-04-010 | - | Port `projects/doctype/project/costing/drivers.py` | S | 4 | `erp_projects` | PRJ-01-001, TRX-04-001 | 112 baris Python |
| PRJ-04-011 | - | Port 7 file utilitas kecil | S | 4 | `erp_projects` | PRJ-01-001 | 138 baris Python |

## PRJ-05 Dokumen transaksi

**Kriteria selesai:** Siklus Draft -> Submit -> Cancel -> Amend berjalan; posting GL/stok (bila ada) identik dengan Python pada data uji (differential test); status dokumen sumber ikut ter-update; tes Python diport dan lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| PRJ-05-001 | selesai | Transaksi: Project Update | S | 4 | `erp_projects` | PRJ-01-001, FRM-04-002, PRJ-04-001, PRJ-04-002 | 24 Des 2026 (sesi crm-projects): Project Update. |
| PRJ-05-002 | dikerjakan | Transaksi: Timesheet | L | 4 | `erp_projects` | PRJ-01-001, FRM-04-002, PRJ-04-001, PRJ-04-002 | 24 Des 2026 (sesi crm-projects): Timesheet, akses, `make_sales_invoice` (tanpa `set_missing_values`). |

## PRJ-06 Pemetaan antar dokumen

**Kriteria selesai:** Pemetaan berbasis metadata (dokumen generik), tanpa dependensi crate ke modul sumber; hasil sama dengan `get_mapped_doc` Python untuk data uji.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| PRJ-06-001 | selesai | `make_timesheet`: Task -> Timesheet | S | 4 | `erp_projects` | FRM-04-002, PRJ-02-006, PRJ-05-002 | 24 Des 2026 (sesi crm-projects): make_timesheet`. |

## PRJ-07 Laporan

**Kriteria selesai:** Filter, kolom, dan total sama dengan laporan Python pada data uji yang sama.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| PRJ-07-001 | selesai | Laporan (Script Report): Daily Timesheet Summary | S | 4 | `erp_projects` | FRM-08-001, PRJ-05-002 | 24 Des 2026 (sesi crm-projects): Laporan. |
| PRJ-07-002 | - | Laporan (Script Report): Delayed Tasks Summary | M | 4 | `erp_projects` | FRM-08-001, PRJ-02-006 | 137 baris Python, 46 baris JS filter; DocType acuan: Task |
| PRJ-07-003 | - | Laporan (Script Report): Project Summary | M | 4 | `erp_projects` | FRM-08-001, PRJ-02-003 | 154 baris Python, 41 baris JS filter; DocType acuan: Project |
| PRJ-07-004 | - | Laporan (Script Report): Project wise Stock Tracking | M | 4 | `erp_projects` | FRM-08-001, PRJ-02-003 | 145 baris Python, 6 baris JS filter; DocType acuan: Project |
| PRJ-07-005 | - | Laporan (Script Report): Timesheet Billing Summary | M | 4 | `erp_projects` | FRM-08-001, PRJ-05-002 | 202 baris Python, 62 baris JS filter; DocType acuan: Timesheet |

## PRJ-08 Job terjadwal dan event

**Kriteria selesai:** Terdaftar di scheduler/event bus `frappe_core`; idempoten bila diulang; dicatat di log job.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| PRJ-08-001 | - | Job hourly: `erpnext.projects.doctype.project.project.hourly_reminder` | S | 4 | `erp_projects` | FRM-07-002 | - |
| PRJ-08-002 | - | Job hourly_maintenance: `erpnext.projects.doctype.project.project.collect_project_status` | S | 4 | `erp_projects` | FRM-07-002 | - |
| PRJ-08-003 | - | Job hourly_maintenance: `erpnext.projects.doctype.project.project.project_status_update_reminder` | S | 4 | `erp_projects` | FRM-07-002 | - |
| PRJ-08-004 | selesai | Job daily_maintenance: `erpnext.projects.doctype.task.task.set_tasks_as_overdue` | S | 4 | `erp_projects` | FRM-07-002 | 23 Des 2026 (sesi crm-projects): `set_tasks_as_overdue`. |
| PRJ-08-005 | selesai | Job daily_maintenance: `erpnext.projects.doctype.project.project.update_project_sales_billing` | S | 4 | `erp_projects` | FRM-07-002 | 24 Des 2026 (sesi crm-projects): update_project_sales_billing`. |
| PRJ-08-006 | - | Job daily_maintenance: `erpnext.projects.doctype.project.project.send_project_status_email_to_users` | S | 4 | `erp_projects` | FRM-07-002 | - |

## PRJ-09 Endpoint API

**Kriteria selesai:** Kontrak request/response terdokumentasi; permission dicek; tes API lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| PRJ-09-001 | dikerjakan | Endpoint API di `projects/doctype/project/costing/accounts.py` (2) | S | 4 | `erp_projects` | FRM-06-002 | 24 Des 2026 (sesi crm-projects): Terdaftar di `/api/method`; sebagian endpoint belum diuji. |
| PRJ-09-002 | - | Endpoint API di `projects/doctype/project/costing/project_budgets.py` (4) | S | 4 | `erp_projects` | FRM-06-002 | create_project_budget, get_budget_defaults, get_budget_periods, get_project_budgets |
| PRJ-09-003 | - | Endpoint API di `projects/doctype/project/costing/project_costing.py` (2) | S | 4 | `erp_projects` | FRM-06-002 | get_project_costing, get_project_invoices |
| PRJ-09-004 | dikerjakan | Endpoint API di `projects/doctype/project/project.py` (7) | M | 4 | `erp_projects` | FRM-06-002 | 24 Des 2026 (sesi crm-projects): Tanpa `create_kanban_board_if_not_exists` (Kanban Board belum ada di inti). |
| PRJ-09-005 | - | Endpoint API di `projects/doctype/project/project_overview.py` (1) | S | 4 | `erp_projects` | FRM-06-002 | get_project_overview |
| PRJ-09-006 | dikerjakan | Endpoint API di `projects/doctype/task/task.py` (6) | S | 4 | `erp_projects` | FRM-06-002 | 23 Des 2026 (sesi crm-projects): Sebagian fungsi (`set_multiple_status`, `check_if_child_exists`, `get_activity_cost`), belum di `/api/method`. |
| PRJ-09-007 | - | Endpoint API di `projects/doctype/timesheet/timesheet.py` (7) | M | 4 | `erp_projects` | FRM-06-002 | get_activity_cost, get_events, get_projectwise_timesheet_data, get_timesheet, get_timesheet_data, get_timesheet_detail_rate, make_sales_invoice |
| PRJ-09-008 | - | Endpoint API di `projects/utils.py` (1) | S | 4 | `erp_projects` | FRM-06-002 | query_task |

## PRJ-10 UI (bergantung keputusan frontend)

**Kriteria selesai:** Form/list berfungsi setara dengan JS lama sesuai keputusan frontend.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| PRJ-10-001 | - | UI form/list: Activity Type | S | 4 | `erp_projects` | FRM-01-003 | 15 baris JS |
| PRJ-10-002 | - | UI form/list: Project | L | 4 | `erp_projects` | FRM-01-003 | 1023 baris JS |
| PRJ-10-003 | - | UI form/list: Project Template | S | 4 | `erp_projects` | FRM-01-003 | 34 baris JS |
| PRJ-10-004 | - | UI form/list: Project Type | S | 4 | `erp_projects` | FRM-01-003 | 4 baris JS |
| PRJ-10-005 | - | UI form/list: Project Update | S | 4 | `erp_projects` | FRM-01-003 | 15 baris JS |
| PRJ-10-006 | - | UI form/list: Projects Settings | S | 4 | `erp_projects` | FRM-01-003 | 6 baris JS |
| PRJ-10-007 | - | UI form/list: Task | M | 4 | `erp_projects` | FRM-01-003 | 244 baris JS |
| PRJ-10-008 | - | UI form/list: Task Type | S | 4 | `erp_projects` | FRM-01-003 | 7 baris JS |
| PRJ-10-009 | - | UI form/list: Timesheet | M | 4 | `erp_projects` | FRM-01-003 | 587 baris JS |

## PRJ-11 Uji integrasi dan penerimaan modul

**Kriteria selesai:** Alur bisnis utama modul berjalan ujung ke ujung di Rust dan hasilnya cocok dengan ERPNext Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| PRJ-11-001 | - | Uji alur ujung ke ujung modul Projects (differential test vs ERPNext Python) | M | 4 | `erp_projects` | PRJ-05-001, PRJ-05-002, PRJ-06-001, FRM-11-001 | - |
