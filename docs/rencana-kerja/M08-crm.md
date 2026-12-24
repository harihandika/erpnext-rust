# M08. CRM

Analisis modul: [../modules/08-crm.md](../modules/08-crm.md).  
Crate: `erp_crm` (fase 2), `erp_party` (fase 2), `erp_buying` (fase 3), `erp_selling` (fase 3).  
Butuh crate lain selesai lebih dulu: `frappe_core`, `erp_accounts_core`, `erp_setup`, `erp_stock_core`, `erp_transactions`.

**Jumlah tugas:** 78  
**Selesai:** 22 tugas, 30 dari 137 poin  
**Total poin relatif:** 137  
**Sebaran ukuran:** S 56, M 19, L 3

| Paket | Nama | Tugas | Poin |
|---|---|---|---|
| CRM-01 | Model dan skema | 1 | 3 |
| CRM-02 | Master data | 12 | 37 |
| CRM-03 | Settings | 2 | 4 |
| CRM-04 | Logika inti (engine) | 6 | 14 |
| CRM-05 | Dokumen transaksi | 2 | 4 |
| CRM-06 | Pemetaan antar dokumen | 9 | 9 |
| CRM-07 | Laporan | 9 | 23 |
| CRM-08 | Job terjadwal dan event | 12 | 12 |
| CRM-09 | Endpoint API | 9 | 9 |
| CRM-10 | UI (bergantung keputusan frontend) | 15 | 19 |
| CRM-11 | Uji integrasi dan penerimaan modul | 1 | 3 |

## CRM-01 Model dan skema

**Kriteria selesai:** Struct Rust dibangkitkan dari JSON DocType (termasuk child table); tabel kompatibel dengan skema `tab<DocType>`; round-trip baca/tulis lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| CRM-01-001 | selesai | Model 28 DocType (13 child table) untuk `erp_crm` | M | 2 | `erp_crm` | FRM-02-002, FRM-03-002 | Struct dibangkitkan di crates/erp_crm/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |

## CRM-02 Master data

**Kriteria selesai:** Validasi, naming, default, dan permission sama dengan Python; hook controller diport; tes Python DocType ini diport dan lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| CRM-02-001 | dikerjakan | Master: Appointment | L | 2 | `erp_crm` | CRM-01-001, FRM-04-002 | 24 Des 2026 (sesi crm-projects): Appointment. Belum: email konfirmasi, token verifikasi, halaman portal. |
| CRM-02-002 | selesai | Master: Campaign | S | 2 | `erp_crm` | CRM-01-001, FRM-04-002 | 24 Des 2026 (sesi crm-projects): Campaign dan UTM Campaign. |
| CRM-02-003 | selesai | Master: Competitor | S | 2 | `erp_crm` | CRM-01-001, FRM-04-002 | Tanpa logika di Python; penamaan, field wajib, baca, hapus diuji: crates/erp_crm/tests/plain.rs (memory+PG). |
| CRM-02-004 | dikerjakan | Master: Contract Template | S | 2 | `erp_crm` | CRM-01-001, FRM-04-002 | 23 Des 2026 (sesi crm-projects): Contract Template tanpa Jinja penuh. |
| CRM-02-005 | dikerjakan | Master: Email Campaign | M | 2 | `erp_crm` | CRM-01-001, FRM-04-002 | 24 Des 2026 (sesi crm-projects): Email Campaign; pengiriman email belum. |
| CRM-02-006 | dikerjakan | Master: Lead | L | 2 | `erp_crm` | CRM-01-001, FRM-04-002 | 24 Des 2026 (sesi crm-projects): Lead. Belum: `onload`, teks alamat dan template pajak di `get_lead_details`. |
| CRM-02-007 | selesai | Master: Market Segment | S | 2 | `erp_crm` | CRM-01-001, FRM-04-002 | Tanpa logika di Python; penamaan, field wajib, baca, hapus diuji: crates/erp_crm/tests/plain.rs (memory+PG). |
| CRM-02-008 | dikerjakan | Master: Opportunity | L | 2 | `erp_crm` | CRM-01-001, FRM-04-002 | 24 Des 2026 (sesi crm-projects): Opportunity. Belum: `onload`, Party Specific Item, `address_display`, salin email. |
| CRM-02-009 | selesai | Master: Opportunity Lost Reason | S | 2 | `erp_crm` | CRM-01-001, FRM-04-002 | Tanpa logika di Python; penamaan, field wajib, baca, hapus diuji: crates/erp_crm/tests/plain.rs (memory+PG). |
| CRM-02-010 | selesai | Master: Opportunity Type | S | 2 | `erp_crm` | CRM-01-001, FRM-04-002 | Tanpa logika di Python; penamaan, field wajib, baca, hapus diuji: crates/erp_crm/tests/plain.rs (memory+PG). |
| CRM-02-011 | dikerjakan | Master: Prospect | M | 2 | `erp_crm` | CRM-01-001, FRM-04-002 | 24 Des 2026 (sesi crm-projects): Prospect. Belum: `onload`, salin email. |
| CRM-02-012 | selesai | Master: Sales Stage | S | 2 | `erp_crm` | CRM-01-001, FRM-04-002 | Tanpa logika di Python; penamaan, field wajib, baca, hapus diuji: crates/erp_crm/tests/plain.rs (memory+PG). |

## CRM-03 Settings

**Kriteria selesai:** Nilai default dan validasi sama dengan Python; dibaca lewat API settings `frappe_core`.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| CRM-03-001 | selesai | Settings: Appointment Booking Settings | M | 2 | `erp_crm` | CRM-01-001, FRM-04-002 | Logika controller diport penuh: crates/erp_crm/src/booking.rs, tests/booking.rs (memory+PG). Menambah DocType inti Frappe Assignment Rule User. |
| CRM-03-002 | selesai | Settings: CRM Settings | S | 2 | `erp_crm` | CRM-01-001, FRM-04-002 | 24 Des 2026 (sesi crm-projects): CRM Settings, termasuk Custom Field `crm_deal`. |

## CRM-04 Logika inti (engine)

**Kriteria selesai:** Fungsi publik diport dengan unit test; untuk perhitungan uang/stok ada golden test yang dibandingkan dengan output Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| CRM-04-001 | dikerjakan | Port `crm/utils.py` | M | 2 | `erp_crm` | CRM-01-001 | 24 Des 2026 (sesi crm-projects): crm/utils.py`. Belum: salin email dan `link_existing_conversations`. |
| CRM-04-002 | selesai | Port `crm/frappe_crm_api.py` | M | 2 | `erp_crm` | CRM-01-001 | 24 Des 2026 (sesi crm-projects): frappe_crm_api.py`. |
| CRM-04-003 | dikerjakan | Port `crm/doctype/lead/mapper.py` | M | 2 | `erp_crm` | CRM-01-001 | 24 Des 2026 (sesi crm-projects): Mapper Lead. Belum: `make_lead_from_communication`. |
| CRM-04-004 | dikerjakan | Port `crm/doctype/opportunity/mapper.py` | M | 2 | `erp_crm` | CRM-01-001 | 24 Des 2026 (sesi crm-projects): Mapper Opportunity. Belum: `make_opportunity_from_communication`. |
| CRM-04-005 | selesai | Port `crm/doctype/utils.py` | S | 2 | `erp_crm` | CRM-01-001 | 24 Des 2026 (sesi crm-projects): crm/doctype/utils.py`. |
| CRM-04-006 | - | Port 2 file utilitas kecil | S | 2 | `erp_crm` | CRM-01-001 | 16 baris Python |

## CRM-05 Dokumen transaksi

**Kriteria selesai:** Siklus Draft -> Submit -> Cancel -> Amend berjalan; posting GL/stok (bila ada) identik dengan Python pada data uji (differential test); status dokumen sumber ikut ter-update; tes Python diport dan lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| CRM-05-001 | dikerjakan | Transaksi: Contract | M | 2 | `erp_crm` | CRM-01-001, FRM-04-002, CRM-04-001, CRM-04-002 | 24 Des 2026 (sesi crm-projects): Contract. Belum: akses per jenis pihak. |
| CRM-05-002 | selesai | Transaksi: Contract Fulfilment Checklist | S | 2 | `erp_crm` | CRM-01-001, FRM-04-002, CRM-04-001, CRM-04-002 | 23 Des 2026 (sesi crm-projects): Contract Fulfilment Checklist. |

## CRM-06 Pemetaan antar dokumen

**Kriteria selesai:** Pemetaan berbasis metadata (dokumen generik), tanpa dependensi crate ke modul sumber; hasil sama dengan `get_mapped_doc` Python untuk data uji.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| CRM-06-001 | dikerjakan | `_make_customer`: Lead -> Customer | S | 2 | `erp_party` | FRM-04-002, CRM-02-006, SEL-02-001 | 24 Des 2026 (sesi crm-projects): Mapper menghasilkan dokumen belum tersimpan. Belum: `set_missing_values`, pajak, total sebelum disimpan. |
| CRM-06-002 | selesai | `make_opportunity`: Lead -> Opportunity | S | 2 | `erp_crm` | FRM-04-002, CRM-02-006, CRM-02-008 | 24 Des 2026 (sesi crm-projects): Ke Opportunity. |
| CRM-06-003 | - | `make_quotation`: Lead -> Quotation | S | 3 | `erp_selling` | FRM-04-002, CRM-02-006, SEL-05-004 | Crate ditentukan oleh DocType tujuan |
| CRM-06-004 | - | `make_customer`: Opportunity -> Customer | S | 2 | `erp_party` | FRM-04-002, CRM-02-008, SEL-02-001 | Crate ditentukan oleh DocType tujuan |
| CRM-06-005 | - | `make_quotation`: Opportunity -> Quotation | S | 3 | `erp_selling` | FRM-04-002, CRM-02-008, SEL-05-004 | Crate ditentukan oleh DocType tujuan |
| CRM-06-006 | - | `make_request_for_quotation`: Opportunity -> Request for Quotation | S | 3 | `erp_buying` | FRM-04-002, CRM-02-008, BUY-05-002 | Crate ditentukan oleh DocType tujuan |
| CRM-06-007 | - | `make_supplier_quotation`: Opportunity -> Supplier Quotation | S | 3 | `erp_buying` | FRM-04-002, CRM-02-008, BUY-05-003 | Crate ditentukan oleh DocType tujuan |
| CRM-06-008 | - | `make_customer`: Prospect -> Customer | S | 2 | `erp_party` | FRM-04-002, CRM-02-011, SEL-02-001 | Crate ditentukan oleh DocType tujuan |
| CRM-06-009 | selesai | `make_opportunity`: Prospect -> Opportunity | S | 2 | `erp_crm` | FRM-04-002, CRM-02-011, CRM-02-008 | 23 Des 2026 (sesi crm-projects): Prospect ke Opportunity. |

## CRM-07 Laporan

**Kriteria selesai:** Filter, kolom, dan total sama dengan laporan Python pada data uji yang sama.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| CRM-07-001 | selesai | Laporan (Script Report): Campaign Efficiency | M | 2 | `erp_crm` | FRM-08-001, CRM-02-006 | 24 Des 2026 (sesi crm-projects): Laporan. |
| CRM-07-002 | - | Laporan (Script Report): First Response Time for Opportunity | S | 2 | `erp_crm` | FRM-08-001, CRM-02-008 | 47 baris Python, 51 baris JS filter; DocType acuan: Opportunity |
| CRM-07-003 | dikerjakan | Laporan (Script Report): Lead Conversion Time | M | 2 | `erp_crm` | FRM-08-001, CRM-02-008 | 24 Des 2026 (sesi crm-projects): Butuh DocType Communication (diuji dengan definisi tiruan). |
| CRM-07-004 | - | Laporan (Script Report): Lead Details | M | 2 | `erp_crm` | FRM-08-001, CRM-02-006 | 142 baris Python, 51 baris JS filter; DocType acuan: Lead |
| CRM-07-005 | - | Laporan (Script Report): Lead Owner Efficiency | S | 2 | `erp_crm` | FRM-08-001, CRM-02-006 | 37 baris Python, 18 baris JS filter; DocType acuan: Lead |
| CRM-07-006 | - | Laporan (Script Report): Lost Opportunity | M | 2 | `erp_crm` | FRM-08-001, CRM-02-008 | 136 baris Python, 60 baris JS filter; DocType acuan: Opportunity |
| CRM-07-007 | - | Laporan (Script Report): Opportunity Summary by Sales Stage | M | 2 | `erp_crm` | FRM-08-001, CRM-02-008 | 280 baris Python, 64 baris JS filter; DocType acuan: Opportunity |
| CRM-07-008 | - | Laporan (Script Report): Prospects Engaged But Not Converted | M | 2 | `erp_crm` | FRM-08-001, CRM-02-006 | 167 baris Python, 25 baris JS filter; DocType acuan: Lead |
| CRM-07-009 | - | Laporan (Script Report): Sales Pipeline Analytics | M | 2 | `erp_crm` | FRM-08-001, CRM-02-008 | 326 baris Python, 69 baris JS filter; DocType acuan: Opportunity |

## CRM-08 Job terjadwal dan event

**Kriteria selesai:** Terdaftar di scheduler/event bus `frappe_core`; idempoten bila diulang; dicatat di log job.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| CRM-08-001 | selesai | Job hourly_maintenance: `erpnext.crm.doctype.appointment.appointment.handle_expired_unverified_appointments` | S | 2 | `erp_crm` | FRM-07-002 | 24 Des 2026 (sesi crm-projects): Job dan event. |
| CRM-08-002 | selesai | Job daily_maintenance: `erpnext.crm.doctype.opportunity.opportunity.auto_close_opportunity` | S | 2 | `erp_crm` | FRM-07-002 | 23 Des 2026 (sesi crm-projects): `auto_close_opportunity`. |
| CRM-08-003 | selesai | Job daily_maintenance: `erpnext.crm.doctype.contract.contract.update_status_for_contracts` | S | 2 | `erp_crm` | FRM-07-002 | 23 Des 2026 (sesi crm-projects): `update_status_for_contracts`. |
| CRM-08-004 | - | Job daily_maintenance: `erpnext.crm.doctype.email_campaign.email_campaign.send_email_to_leads_or_contacts` | S | 2 | `erp_crm` | FRM-07-002 | - |
| CRM-08-005 | selesai | Job daily_maintenance: `erpnext.crm.doctype.email_campaign.email_campaign.set_email_campaign_status` | S | 2 | `erp_crm` | FRM-07-002 | 23 Des 2026 (sesi crm-projects): `set_email_campaign_status`. |
| CRM-08-006 | selesai | Job daily_maintenance: `erpnext.crm.utils.open_leads_opportunities_based_on_todays_event` | S | 2 | `erp_crm` | FRM-07-002 | 23 Des 2026 (sesi crm-projects): Buka Lead/Opportunity dari Event hari ini. |
| CRM-08-007 | dikerjakan | Event `Communication`.after_insert -> `erpnext.crm.utils.link_communications_with_prospect` | S | 2 | `erp_crm` | FRM-04-005 | 24 Des 2026 (sesi crm-projects): Handler diport; baru berjalan setelah DocType Communication, Contact Us Settings, atau Email Unsubscribe ada. |
| CRM-08-008 | - | Event `Communication`.after_insert -> `erpnext.crm.utils.update_modified_timestamp` | S | 2 | `erp_crm` | FRM-04-005 | - |
| CRM-08-009 | selesai | Event `Event`.after_insert -> `erpnext.crm.utils.link_events_with_prospect` | S | 2 | `erp_crm` | FRM-04-005 | 23 Des 2026 (sesi crm-projects): `Event.after_insert`. |
| CRM-08-010 | - | Event `Contact Us Settings`.on_update -> `erpnext.crm.utils.disable_opportunity_creation_on_contact_us_disabled` | S | 2 | `erp_crm` | FRM-04-005 | - |
| CRM-08-011 | dikerjakan | Event `Contact`.validate -> `erpnext.crm.utils.update_lead_phone_numbers` | S | 2 | `erp_crm` | FRM-04-005 | 24 Des 2026 (sesi crm-projects): Contact.validate`; percakapan Telephony belum. |
| CRM-08-012 | - | Event `Email Unsubscribe`.after_insert -> `erpnext.crm.doctype.email_campaign.email_campaign.unsubscribe_recipient` | S | 2 | `erp_crm` | FRM-04-005 | - |

## CRM-09 Endpoint API

**Kriteria selesai:** Kontrak request/response terdokumentasi; permission dicek; tes API lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| CRM-09-001 | selesai | Endpoint API di `crm/doctype/campaign/campaign.py` (1) | S | 2 | `erp_crm` | FRM-06-002 | 24 Des 2026 (sesi crm-projects): Terdaftar di `/api/method`. |
| CRM-09-002 | - | Endpoint API di `crm/doctype/contract_template/contract_template.py` (1) | S | 2 | `erp_crm` | FRM-06-002 | get_contract_template |
| CRM-09-003 | - | Endpoint API di `crm/doctype/lead/lead.py` (3) | S | 2 | `erp_crm` | FRM-06-002 | add_lead_to_prospect, create_prospect_and_contact, get_lead_details |
| CRM-09-004 | dikerjakan | Endpoint API di `crm/doctype/lead/mapper.py` (2) | S | 2 | `erp_crm` | FRM-06-002 | 24 Des 2026 (sesi crm-projects): Tanpa `make_lead_from_communication`. |
| CRM-09-005 | - | Endpoint API di `crm/doctype/opportunity/mapper.py` (1) | S | 2 | `erp_crm` | FRM-06-002 | make_opportunity_from_communication |
| CRM-09-006 | - | Endpoint API di `crm/doctype/opportunity/opportunity.py` (3) | S | 2 | `erp_crm` | FRM-06-002 | declare_enquiry_lost, get_item_details, set_multiple_status |
| CRM-09-007 | - | Endpoint API di `crm/doctype/prospect/prospect.py` (1) | S | 2 | `erp_crm` | FRM-06-002 | get_opportunities |
| CRM-09-008 | - | Endpoint API di `crm/frappe_crm_api.py` (2) | S | 2 | `erp_crm` | FRM-06-002 | create_customer, create_prospect_against_crm_deal |
| CRM-09-009 | - | Endpoint API di `crm/utils.py` (4) | S | 2 | `erp_crm` | FRM-06-002 | add_note, delete_note, edit_note, get_open_activities |

## CRM-10 UI (bergantung keputusan frontend)

**Kriteria selesai:** Form/list berfungsi setara dengan JS lama sesuai keputusan frontend.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| CRM-10-001 | - | UI form/list: Appointment | S | 2 | `erp_crm` | FRM-01-003 | 26 baris JS |
| CRM-10-002 | - | UI form/list: Appointment Booking Settings | S | 2 | `erp_crm` | FRM-01-003 | 14 baris JS |
| CRM-10-003 | - | UI form/list: CRM Settings | S | 2 | `erp_crm` | FRM-01-003 | 36 baris JS |
| CRM-10-004 | - | UI form/list: Campaign | S | 2 | `erp_crm` | FRM-01-003 | 36 baris JS |
| CRM-10-005 | - | UI form/list: Competitor | S | 2 | `erp_crm` | FRM-01-003 | 7 baris JS |
| CRM-10-006 | - | UI form/list: Contract | S | 2 | `erp_crm` | FRM-01-003 | 51 baris JS |
| CRM-10-007 | - | UI form/list: Contract Template | S | 2 | `erp_crm` | FRM-01-003 | 6 baris JS |
| CRM-10-008 | - | UI form/list: Email Campaign | S | 2 | `erp_crm` | FRM-01-003 | 19 baris JS |
| CRM-10-009 | - | UI form/list: Lead | M | 2 | `erp_crm` | FRM-01-003 | 312 baris JS |
| CRM-10-010 | - | UI form/list: Market Segment | S | 2 | `erp_crm` | FRM-01-003 | 6 baris JS |
| CRM-10-011 | - | UI form/list: Opportunity | M | 2 | `erp_crm` | FRM-01-003 | 496 baris JS |
| CRM-10-012 | - | UI form/list: Opportunity Lost Reason | S | 2 | `erp_crm` | FRM-01-003 | 6 baris JS |
| CRM-10-013 | - | UI form/list: Opportunity Type | S | 2 | `erp_crm` | FRM-01-003 | 6 baris JS |
| CRM-10-014 | - | UI form/list: Prospect | S | 2 | `erp_crm` | FRM-01-003 | 57 baris JS |
| CRM-10-015 | - | UI form/list: Sales Stage | S | 2 | `erp_crm` | FRM-01-003 | 6 baris JS |

## CRM-11 Uji integrasi dan penerimaan modul

**Kriteria selesai:** Alur bisnis utama modul berjalan ujung ke ujung di Rust dan hasilnya cocok dengan ERPNext Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| CRM-11-001 | - | Uji alur ujung ke ujung modul CRM (differential test vs ERPNext Python) | M | 3 | `erp_selling` | CRM-05-001, CRM-05-002, CRM-06-001, CRM-06-002, CRM-06-003, FRM-11-001 | - |
