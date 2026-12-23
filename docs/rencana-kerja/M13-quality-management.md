# M13. Quality Management

Analisis modul: [../modules/13-quality-management.md](../modules/13-quality-management.md).  
Crate: `erp_quality` (fase 0).  
Butuh crate lain selesai lebih dulu: `frappe_core`.

**Jumlah tugas:** 22  
**Selesai:** 11 tugas, 13 dari 26 poin  
**Total poin relatif:** 26  
**Sebaran ukuran:** S 20, M 2

| Paket | Nama | Tugas | Poin |
|---|---|---|---|
| QMS-01 | Model dan skema | 1 | 1 |
| QMS-02 | Master data | 8 | 10 |
| QMS-07 | Laporan | 1 | 1 |
| QMS-08 | Job terjadwal dan event | 1 | 1 |
| QMS-09 | Endpoint API | 2 | 2 |
| QMS-10 | UI (bergantung keputusan frontend) | 8 | 8 |
| QMS-11 | Uji integrasi dan penerimaan modul | 1 | 3 |

## QMS-01 Model dan skema

**Kriteria selesai:** Struct Rust dibangkitkan dari JSON DocType (termasuk child table); tabel kompatibel dengan skema `tab<DocType>`; round-trip baca/tulis lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| QMS-01-001 | selesai | Model 16 DocType (8 child table) untuk `erp_quality` | S | 0 | `erp_quality` | FRM-02-002, FRM-03-002 | erp_quality: 16 struct dibangkitkan build.rs dari doctypes/*.json; tes baca/tulis dokumen API. |

## QMS-02 Master data

**Kriteria selesai:** Validasi, naming, default, dan permission sama dengan Python; hook controller diport; tes Python DocType ini diport dan lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| QMS-02-001 | selesai | Master: Non Conformance | S | 0 | `erp_quality` | QMS-01-001, FRM-04-002 | Naming, default, validasi, fetch_from process_owner jalan; semua tes Python diport dan lulus, termasuk Quality Manager membuat Non Conformance. |
| QMS-02-002 | selesai | Master: Quality Action | S | 0 | `erp_quality` | QMS-01-001, FRM-04-002 | Hook validate (status dari resolusi) diport; tes Python lulus. Permission dari JSON DocType berlaku lewat frappe_core::permissions. |
| QMS-02-003 | selesai | Master: Quality Feedback | S | 0 | `erp_quality` | QMS-01-001, FRM-04-002 | set_parameters + validate diport; 5 tes Python lulus, termasuk Quality Manager memilih template (search_link diganti permissions::get_list). |
| QMS-02-004 | selesai | Master: Quality Feedback Template | S | 0 | `erp_quality` | QMS-01-001, FRM-04-002 | validate (parameter kosong/duplikat) diport; tes Python lulus. Permission dari JSON DocType berlaku lewat frappe_core::permissions. |
| QMS-02-005 | selesai | Master: Quality Goal | S | 0 | `erp_quality` | QMS-01-001, FRM-04-002 | Tanpa hook controller; naming/default/validasi generik dan tes Python lulus. Permission dari JSON DocType berlaku lewat frappe_core::permissions. |
| QMS-02-006 | selesai | Master: Quality Meeting | S | 0 | `erp_quality` | QMS-01-001, FRM-04-002 | Naming format:QA-MEET-{YY}-{MM}-{DD}-{###} dan tes Python lulus. Permission dari JSON DocType berlaku lewat frappe_core::permissions. |
| QMS-02-007 | selesai | Master (pohon): Quality Procedure | M | 0 | `erp_quality` | QMS-01-001, FRM-04-002, FRM-03-005 | Controller (before_save, on_update, on_trash) dan get_children (dengan cek read) diport; endpoint get_children dan add_node lewat /api/method (FRM-06-002, er... |
| QMS-02-008 | selesai | Master: Quality Review | S | 0 | `erp_quality` | QMS-01-001, FRM-04-002 | validate (salin objective dari goal, cek objective, status) diport; 5 tes Python lulus. Permission dari JSON DocType berlaku lewat frappe_core::permissions. |

## QMS-07 Laporan

**Kriteria selesai:** Filter, kolom, dan total sama dengan laporan Python pada data uji yang sama.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| QMS-07-001 | - | Laporan (Script Report): Review | S | 0 | `erp_quality` | FRM-08-001, QMS-02-002 | 36 baris Python, 0 baris JS filter; DocType acuan: Quality Action |

## QMS-08 Job terjadwal dan event

**Kriteria selesai:** Terdaftar di scheduler/event bus `frappe_core`; idempoten bila diulang; dicatat di log job.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| QMS-08-001 | selesai | Job daily_maintenance: `erpnext.quality_management.doctype.quality_review.quality_review.review` | S | 0 | `erp_quality` | FRM-07-002 | erp_quality::register mendaftarkan jobs::review sebagai daily_maintenance dengan method Python yang sama; diuji lewat scheduler (offset site, sekali sehari, ... |

## QMS-09 Endpoint API

**Kriteria selesai:** Kontrak request/response terdokumentasi; permission dicek; tes API lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| QMS-09-001 | dikerjakan | Endpoint API di `quality_management/doctype/quality_feedback/quality_feedback.py` (1) | S | 0 | `erp_quality` | FRM-06-002 | 23 Des 2026 (sesi crm-projects): `set_parameters` di `/api/method/erpnext.quality_management.doctype.quality_feedback.quality_feedback.set_parameters` (POST,... |
| QMS-09-002 | selesai | Endpoint API di `quality_management/doctype/quality_procedure/quality_procedure.py` (2) | S | 0 | `erp_quality` | FRM-06-002 | 23 Des 2026 (sesi crm-projects): `add_node` dan `get_children` (sudah ada sebelumnya, tes lulus). |

## QMS-10 UI (bergantung keputusan frontend)

**Kriteria selesai:** Form/list berfungsi setara dengan JS lama sesuai keputusan frontend.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| QMS-10-001 | - | UI form/list: Non Conformance | S | 0 | `erp_quality` | FRM-01-003 | 7 baris JS |
| QMS-10-002 | - | UI form/list: Quality Action | S | 0 | `erp_quality` | FRM-01-003 | 4 baris JS |
| QMS-10-003 | - | UI form/list: Quality Feedback | S | 0 | `erp_quality` | FRM-01-003 | 10 baris JS |
| QMS-10-004 | - | UI form/list: Quality Feedback Template | S | 0 | `erp_quality` | FRM-01-003 | 7 baris JS |
| QMS-10-005 | - | UI form/list: Quality Goal | S | 0 | `erp_quality` | FRM-01-003 | 7 baris JS |
| QMS-10-006 | - | UI form/list: Quality Meeting | S | 0 | `erp_quality` | FRM-01-003 | 14 baris JS |
| QMS-10-007 | - | UI form/list: Quality Procedure | S | 0 | `erp_quality` | FRM-01-003 | 59 baris JS |
| QMS-10-008 | - | UI form/list: Quality Review | S | 0 | `erp_quality` | FRM-01-003 | 24 baris JS |

## QMS-11 Uji integrasi dan penerimaan modul

**Kriteria selesai:** Alur bisnis utama modul berjalan ujung ke ujung di Rust dan hasilnya cocok dengan ERPNext Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| QMS-11-001 | - | Uji alur ujung ke ujung modul Quality Management (differential test vs ERPNext Python) | M | 0 | `erp_quality` | QMS-02-001, QMS-02-002, QMS-02-003, FRM-11-001 | - |
