# M11. Support

Analisis modul: [../modules/11-support.md](../modules/11-support.md).  
Crate: `erp_maintenance` (fase 5), `erp_support` (fase 5).  
Butuh crate lain selesai lebih dulu: `frappe_core`, `erp_setup`, `erp_stock_core`.

**Jumlah tugas:** 31  
**Selesai:** 10 tugas, 14 dari 57 poin  
**Total poin relatif:** 57  
**Sebaran ukuran:** S 23, M 6, L 2

| Paket | Nama | Tugas | Poin |
|---|---|---|---|
| SUP-01 | Model dan skema | 1 | 3 |
| SUP-02 | Master data | 5 | 21 |
| SUP-03 | Settings | 1 | 1 |
| SUP-04 | Logika inti (engine) | 1 | 1 |
| SUP-06 | Pemetaan antar dokumen | 2 | 2 |
| SUP-07 | Laporan | 4 | 8 |
| SUP-08 | Job terjadwal dan event | 8 | 8 |
| SUP-09 | Endpoint API | 2 | 2 |
| SUP-10 | UI (bergantung keputusan frontend) | 6 | 8 |
| SUP-11 | Uji integrasi dan penerimaan modul | 1 | 3 |

## SUP-01 Model dan skema

**Kriteria selesai:** Struct Rust dibangkitkan dari JSON DocType (termasuk child table); tabel kompatibel dengan skema `tab<DocType>`; round-trip baca/tulis lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SUP-01-001 | selesai | Model 11 DocType (5 child table) untuk `erp_support` | M | 5 | `erp_support` | FRM-02-002, FRM-03-002 | Struct dibangkitkan di crates/erp_support/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |

## SUP-02 Master data

**Kriteria selesai:** Validasi, naming, default, dan permission sama dengan Python; hook controller diport; tes Python DocType ini diport dan lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SUP-02-001 | dikerjakan | Master: Issue | L | 5 | `erp_support` | SUP-01-001, FRM-04-002 | 23 Des 2026 (sesi crm-projects): Issue. Belum: perilaku dari Communication, `split_issue`. |
| SUP-02-002 | selesai | Master: Issue Priority | S | 5 | `erp_support` | SUP-01-001, FRM-04-002 | Tanpa logika di Python; penamaan, field wajib, baca, hapus diuji: crates/erp_support/tests/plain.rs (memory+PG). |
| SUP-02-003 | selesai | Master: Issue Type | S | 5 | `erp_support` | SUP-01-001, FRM-04-002 | Tanpa logika di Python; penamaan, field wajib, baca, hapus diuji: crates/erp_support/tests/plain.rs (memory+PG). |
| SUP-02-004 | dikerjakan | Master: Service Level Agreement | L | 5 | `erp_support` | SUP-01-001, FRM-04-002 | 24 Des 2026 (sesi crm-projects): SLA. Kondisi tidak dievaluasi (tanpa `safe_eval`). |
| SUP-02-005 | selesai | Master: Warranty Claim | M | 5 | `erp_support` | SUP-01-001, FRM-04-002 | 24 Des 2026 (sesi crm-projects): Warranty Claim, termasuk detail pelanggan bawaan. |

## SUP-03 Settings

**Kriteria selesai:** Nilai default dan validasi sama dengan Python; dibaca lewat API settings `frappe_core`.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SUP-03-001 | selesai | Settings: Support Settings | S | 5 | `erp_support` | SUP-01-001, FRM-04-002 | Tanpa logika di Python; simpan dan baca diuji: crates/erp_support/tests/settings.rs (memory+PG). |

## SUP-04 Logika inti (engine)

**Kriteria selesai:** Fungsi publik diport dengan unit test; untuk perhitungan uang/stok ada golden test yang dibandingkan dengan output Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SUP-04-001 | - | Port 2 file utilitas kecil | S | 5 | `erp_support` | SUP-01-001 | 8 baris Python |

## SUP-06 Pemetaan antar dokumen

**Kriteria selesai:** Pemetaan berbasis metadata (dokumen generik), tanpa dependensi crate ke modul sumber; hasil sama dengan `get_mapped_doc` Python untuk data uji.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SUP-06-001 | selesai | `make_task`: Issue -> Task | S | 5 | `erp_support` | FRM-04-002, SUP-02-001, PRJ-02-006 | 24 Des 2026 (sesi crm-projects): make_task`. |
| SUP-06-002 | selesai | `make_maintenance_visit`: Warranty Claim -> Maintenance Visit | S | 5 | `erp_maintenance` | FRM-04-002, SUP-02-005, MNT-05-002 | 24 Des 2026 (sesi crm-projects): Di `erp_maintenance::visit`. |

## SUP-07 Laporan

**Kriteria selesai:** Filter, kolom, dan total sama dengan laporan Python pada data uji yang sama.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SUP-07-001 | selesai | Laporan (Script Report): First Response Time for Issues | S | 5 | `erp_support` | FRM-08-001, SUP-02-001 | 24 Des 2026 (sesi crm-projects): Laporan. |
| SUP-07-002 | - | Laporan (Script Report): Issue Analytics | M | 5 | `erp_support` | FRM-08-001, SUP-02-001 | 239 baris Python, 140 baris JS filter; DocType acuan: Issue |
| SUP-07-003 | - | Laporan (Script Report): Issue Summary | M | 5 | `erp_support` | FRM-08-001, SUP-02-001 | 384 baris Python, 74 baris JS filter; DocType acuan: Issue |
| SUP-07-004 | - | Laporan (Script Report): Support Hour Distribution | S | 5 | `erp_support` | FRM-08-001, SUP-02-001 | 112 baris Python, 27 baris JS filter; DocType acuan: Issue |

## SUP-08 Job terjadwal dan event

**Kriteria selesai:** Terdaftar di scheduler/event bus `frappe_core`; idempoten bila diulang; dicatat di log job.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SUP-08-001 | selesai | Job hourly: `erpnext.support.doctype.service_level_agreement.service_level_agreement.fail_overdue_agreements` | S | 5 | `erp_support` | FRM-07-002 | 24 Des 2026 (sesi crm-projects): Job dan `Contact.on_trash`. |
| SUP-08-002 | - | Job daily_maintenance: `erpnext.support.doctype.issue.issue.auto_close_tickets` | S | 5 | `erp_support` | FRM-07-002 | - |
| SUP-08-003 | - | Job daily_maintenance: `erpnext.support.doctype.service_level_agreement.service_level_agreement.check_agreement_status` | S | 5 | `erp_support` | FRM-07-002 | - |
| SUP-08-004 | dikerjakan | Event `*`.validate -> `erpnext.support.doctype.service_level_agreement.service_level_agreement.apply` | S | 5 | `erp_support` | FRM-04-005 | 23 Des 2026 (sesi crm-projects): `apply` hanya untuk Issue, bukan `*`. |
| SUP-08-005 | - | Event `Communication`.on_update -> `erpnext.support.doctype.service_level_agreement.service_level_agreement.on_communication_update` | S | 5 | `erp_support` | FRM-04-005 | - |
| SUP-08-006 | dikerjakan | Event `Communication`.on_update -> `erpnext.support.doctype.issue.issue.set_first_response_time` | S | 5 | `erp_support` | FRM-04-005 | 24 Des 2026 (sesi crm-projects): set_first_response_time`; berjalan setelah DocType Communication ada. |
| SUP-08-007 | - | Event `Communication`.on_update -> `erpnext.support.doctype.issue.issue.reopen_issue_without_sla` | S | 5 | `erp_support` | FRM-04-005 | - |
| SUP-08-008 | selesai | Event `Contact`.on_trash -> `erpnext.support.doctype.issue.issue.update_issue` | S | 5 | `erp_support` | FRM-04-005 | 23 Des 2026 (sesi crm-projects): `Contact.on_trash`. |

## SUP-09 Endpoint API

**Kriteria selesai:** Kontrak request/response terdokumentasi; permission dicek; tes API lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SUP-09-001 | dikerjakan | Endpoint API di `support/doctype/issue/issue.py` (4) | S | 5 | `erp_support` | FRM-06-002 | 24 Des 2026 (sesi crm-projects): Tanpa `split_issue` dan `make_issue_from_communication`. |
| SUP-09-002 | dikerjakan | Endpoint API di `support/doctype/service_level_agreement/service_level_agreement.py` (4) | S | 5 | `erp_support` | FRM-06-002 | 24 Des 2026 (sesi crm-projects): Terdaftar; `get_user_time` memakai waktu sistem. |

## SUP-10 UI (bergantung keputusan frontend)

**Kriteria selesai:** Form/list berfungsi setara dengan JS lama sesuai keputusan frontend.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SUP-10-001 | - | UI form/list: Issue | M | 5 | `erp_support` | FRM-01-003 | 196 baris JS |
| SUP-10-002 | - | UI form/list: Issue Priority | S | 5 | `erp_support` | FRM-01-003 | 7 baris JS |
| SUP-10-003 | - | UI form/list: Issue Type | S | 5 | `erp_support` | FRM-01-003 | 6 baris JS |
| SUP-10-004 | - | UI form/list: Service Level Agreement | S | 5 | `erp_support` | FRM-01-003 | 145 baris JS |
| SUP-10-005 | - | UI form/list: Support Settings | S | 5 | `erp_support` | FRM-01-003 | 8 baris JS |
| SUP-10-006 | - | UI form/list: Warranty Claim | S | 5 | `erp_support` | FRM-01-003 | 71 baris JS |

## SUP-11 Uji integrasi dan penerimaan modul

**Kriteria selesai:** Alur bisnis utama modul berjalan ujung ke ujung di Rust dan hasilnya cocok dengan ERPNext Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SUP-11-001 | - | Uji alur ujung ke ujung modul Support (differential test vs ERPNext Python) | M | 5 | `erp_support` | SUP-06-001, SUP-06-002, FRM-11-001 | - |
