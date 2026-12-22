# M14. Regional

Analisis modul: [../modules/14-regional.md](../modules/14-regional.md).  
Crate: `erp_regional` (fase 5).  
Butuh crate lain selesai lebih dulu: `frappe_core`, `erp_accounts_core`, `erp_transactions`, `erp_accounts`.

**Jumlah tugas:** 30  
**Selesai:** 3 tugas, 3 dari 57 poin  
**Total poin relatif:** 57  
**Sebaran ukuran:** S 19, M 10, L 1

| Paket | Nama | Tugas | Poin |
|---|---|---|---|
| REG-01 | Model dan skema | 1 | 1 |
| REG-02 | Master data | 4 | 8 |
| REG-04 | Logika inti (engine) | 6 | 16 |
| REG-07 | Laporan | 4 | 15 |
| REG-08 | Job terjadwal dan event | 8 | 8 |
| REG-09 | Endpoint API | 2 | 2 |
| REG-10 | UI (bergantung keputusan frontend) | 4 | 4 |
| REG-11 | Uji integrasi dan penerimaan modul | 1 | 3 |

## REG-01 Model dan skema

**Kriteria selesai:** Struct Rust dibangkitkan dari JSON DocType (termasuk child table); tabel kompatibel dengan skema `tab<DocType>`; round-trip baca/tulis lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| REG-01-001 | selesai | Model 5 DocType (1 child table) untuk `erp_regional` | S | 5 | `erp_regional` | FRM-02-002, FRM-03-002 | Struct dibangkitkan di crates/erp_regional/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |

## REG-02 Master data

**Kriteria selesai:** Validasi, naming, default, dan permission sama dengan Python; hook controller diport; tes Python DocType ini diport dan lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| REG-02-001 | - | Master: Import Supplier Invoice | M | 5 | `erp_regional` | REG-01-001, FRM-04-002 | 488 baris controller, 296 baris tes |
| REG-02-002 | - | Master: Lower Deduction Certificate | M | 5 | `erp_regional` | REG-01-001, FRM-04-002 | 134 baris controller, 135 baris tes |
| REG-02-003 | selesai | Master: South Africa VAT Settings | S | 5 | `erp_regional` | REG-01-001, FRM-04-002 | Logika controller Python diport penuh: crates/erp_regional/src/masters.rs; test tests/masters.rs (memory+PG). |
| REG-02-004 | selesai | Master: UAE VAT Settings | S | 5 | `erp_regional` | REG-01-001, FRM-04-002 | Logika controller Python diport penuh: crates/erp_regional/src/masters.rs; test tests/masters.rs (memory+PG). |

## REG-04 Logika inti (engine)

**Kriteria selesai:** Fungsi publik diport dengan unit test; untuk perhitungan uang/stok ada golden test yang dibandingkan dengan output Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| REG-04-001 | - | Port `regional/italy/setup.py` | M | 5 | `erp_regional` | REG-01-001 | 494 baris Python |
| REG-04-002 | - | Port `regional/italy/utils.py` | M | 5 | `erp_regional` | REG-01-001 | 494 baris Python |
| REG-04-003 | - | Port `regional/united_arab_emirates/setup.py` | M | 5 | `erp_regional` | REG-01-001 | 279 baris Python |
| REG-04-004 | - | Port `regional/united_arab_emirates/utils.py` | M | 5 | `erp_regional` | REG-01-001 | 196 baris Python |
| REG-04-005 | - | Port `regional/australia/setup.py` | S | 5 | `erp_regional` | REG-01-001 | 86 baris Python |
| REG-04-006 | - | Port 4 file utilitas kecil | M | 5 | `erp_regional` | REG-01-001 | 179 baris Python |

## REG-07 Laporan

**Kriteria selesai:** Filter, kolom, dan total sama dengan laporan Python pada data uji yang sama.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| REG-07-001 | - | Laporan (Script Report): Electronic Invoice Register | S | 5 | `erp_regional` | FRM-08-001, ACC-05-029 | 17 baris Python, 55 baris JS filter; DocType acuan: Sales Invoice |
| REG-07-002 | - | Laporan (Script Report): IRS 1099 | M | 5 | `erp_regional` | FRM-08-001, BUY-02-001 | 177 baris Python, 34 baris JS filter; DocType acuan: Supplier |
| REG-07-003 | - | Laporan (Script Report): UAE VAT 201 | L | 5 | `erp_regional` | FRM-08-001, ACC-05-010 | 496 baris Python, 49 baris JS filter; DocType acuan: GL Entry |
| REG-07-004 | - | Laporan (Script Report): VAT Audit Report | M | 5 | `erp_regional` | FRM-08-001, ACC-05-010 | 270 baris Python, 37 baris JS filter; DocType acuan: GL Entry |

## REG-08 Job terjadwal dan event

**Kriteria selesai:** Terdaftar di scheduler/event bus `frappe_core`; idempoten bila diulang; dicatat di log job.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| REG-08-001 | - | Event `Sales Invoice`.on_submit -> `erpnext.regional.italy.utils.sales_invoice_on_submit` | S | 5 | `erp_regional` | FRM-04-005 | - |
| REG-08-002 | - | Event `Sales Invoice`.on_cancel -> `erpnext.regional.italy.utils.sales_invoice_on_cancel` | S | 5 | `erp_regional` | FRM-04-005 | - |
| REG-08-003 | - | Event `Sales Invoice`.on_trash -> `erpnext.regional.check_deletion_permission` | S | 5 | `erp_regional` | FRM-04-005 | - |
| REG-08-004 | - | Event `Purchase Invoice`.validate -> `erpnext.regional.united_arab_emirates.utils.update_grand_total_for_rcm` | S | 5 | `erp_regional` | FRM-04-005 | - |
| REG-08-005 | - | Event `Purchase Invoice`.validate -> `erpnext.regional.united_arab_emirates.utils.validate_returns` | S | 5 | `erp_regional` | FRM-04-005 | - |
| REG-08-006 | - | Event `Payment Entry`.on_trash -> `erpnext.regional.check_deletion_permission` | S | 5 | `erp_regional` | FRM-04-005 | - |
| REG-08-007 | - | Event `Company`.after_rename -> `erpnext.regional.rename_vat_settings` | S | 5 | `erp_regional` | FRM-04-005 | - |
| REG-08-008 | - | Event `Address`.validate -> `erpnext.regional.italy.utils.set_state_code` | S | 5 | `erp_regional` | FRM-04-005 | - |

## REG-09 Endpoint API

**Kriteria selesai:** Kontrak request/response terdokumentasi; permission dicek; tes API lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| REG-09-001 | - | Endpoint API di `regional/doctype/import_supplier_invoice/import_supplier_invoice.py` (1) | S | 5 | `erp_regional` | FRM-06-002 | process_file_data |
| REG-09-002 | - | Endpoint API di `regional/italy/utils.py` (2) | S | 5 | `erp_regional` | FRM-06-002 | export_invoices, generate_single_invoice |

## REG-10 UI (bergantung keputusan frontend)

**Kriteria selesai:** Form/list berfungsi setara dengan JS lama sesuai keputusan frontend.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| REG-10-001 | - | UI form/list: Import Supplier Invoice | S | 5 | `erp_regional` | FRM-01-003 | 44 baris JS |
| REG-10-002 | - | UI form/list: Lower Deduction Certificate | S | 5 | `erp_regional` | FRM-01-003 | 7 baris JS |
| REG-10-003 | - | UI form/list: South Africa VAT Settings | S | 5 | `erp_regional` | FRM-01-003 | 23 baris JS |
| REG-10-004 | - | UI form/list: UAE VAT Settings | S | 5 | `erp_regional` | FRM-01-003 | 14 baris JS |

## REG-11 Uji integrasi dan penerimaan modul

**Kriteria selesai:** Alur bisnis utama modul berjalan ujung ke ujung di Rust dan hasilnya cocok dengan ERPNext Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| REG-11-001 | - | Uji alur ujung ke ujung modul Regional (differential test vs ERPNext Python) | M | 5 | `erp_regional` | REG-02-001, REG-02-002, REG-02-003, FRM-11-001 | - |
