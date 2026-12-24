# M04. Selling

Analisis modul: [../modules/04-selling.md](../modules/04-selling.md).  
Crate: `erp_crm` (fase 2), `erp_party` (fase 2), `erp_accounts` (fase 3), `erp_buying` (fase 3), `erp_selling` (fase 3), `erp_stock` (fase 3), `erp_projects` (fase 4), `erp_subcontracting` (fase 4), `erp_maintenance` (fase 5).  
Butuh crate lain selesai lebih dulu: `frappe_core`, `erp_accounts_core`, `erp_setup`, `erp_stock_core`, `erp_transactions`, `erp_manufacturing`.

**Jumlah tugas:** 90  
**Selesai:** 5 tugas, 12 dari 243 poin  
**Total poin relatif:** 243  
**Sebaran ukuran:** S 48, M 33, L 7, XL 2

| Paket | Nama | Tugas | Poin |
|---|---|---|---|
| SEL-01 | Model dan skema | 2 | 9 |
| SEL-02 | Master data | 5 | 14 |
| SEL-03 | Settings | 2 | 6 |
| SEL-04 | Logika inti (engine) | 11 | 39 |
| SEL-05 | Dokumen transaksi | 5 | 37 |
| SEL-06 | Pemetaan antar dokumen | 16 | 16 |
| SEL-07 | Laporan | 23 | 67 |
| SEL-08 | Job terjadwal dan event | 1 | 1 |
| SEL-09 | Endpoint API | 13 | 17 |
| SEL-10 | UI (bergantung keputusan frontend) | 11 | 34 |
| SEL-11 | Uji integrasi dan penerimaan modul | 1 | 3 |

## SEL-01 Model dan skema

**Kriteria selesai:** Struct Rust dibangkitkan dari JSON DocType (termasuk child table); tabel kompatibel dengan skema `tab<DocType>`; round-trip baca/tulis lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SEL-01-001 | selesai | Model 4 DocType (3 child table) untuk `erp_party` | S | 2 | `erp_party` | FRM-02-002, FRM-03-002 | Struct dibangkitkan di crates/erp_party/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| SEL-01-002 | selesai | Model 16 DocType (5 child table) untuk `erp_selling` | L | 3 | `erp_selling` | FRM-02-002, FRM-03-002 | Struct dibangkitkan di crates/erp_selling/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |

## SEL-02 Master data

**Kriteria selesai:** Validasi, naming, default, dan permission sama dengan Python; hook controller diport; tes Python DocType ini diport dan lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SEL-02-001 | dikerjakan | Master: Customer | L | 2 | `erp_party` | SEL-01-001, FRM-04-002 | Penamaan, grup, akun per company, limit kredit, pihak internal: crates/erp_party/src/party.rs; test crates/erp_party/tests/party.rs (memory+PG). Belum: konta... |
| SEL-02-002 | selesai | Master: Delivery Schedule Item | S | 3 | `erp_selling` | SEL-01-002, FRM-04-002 | Tanpa logika di Python; penamaan, field wajib, baca, hapus diuji: crates/erp_selling/tests/plain.rs (memory+PG). |
| SEL-02-003 | selesai | Master: Industry Type | S | 3 | `erp_selling` | SEL-01-002, FRM-04-002 | Tanpa logika di Python; penamaan, field wajib, baca, hapus diuji: crates/erp_selling/tests/plain.rs (memory+PG). |
| SEL-02-004 | dikerjakan | Master: Party Specific Item | M | 3 | `erp_selling` | SEL-01-002, FRM-04-002 | Validasi unik: crates/erp_selling/src/settings.rs, tests/settings.rs (memory+PG). Belum: fungsi pencarian item per pihak. |
| SEL-02-005 | selesai | Master: Sales Partner Type | S | 3 | `erp_selling` | SEL-01-002, FRM-04-002 | Tanpa logika di Python; penamaan, field wajib, baca, hapus diuji: crates/erp_selling/tests/plain.rs (memory+PG). |

## SEL-03 Settings

**Kriteria selesai:** Nilai default dan validasi sama dengan Python; dibaca lewat API settings `frappe_core`.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SEL-03-001 | - | Settings: SMS Center | M | 3 | `erp_selling` | SEL-01-002, FRM-04-002 | 185 baris controller, 108 baris tes |
| SEL-03-002 | dikerjakan | Settings: Selling Settings | M | 3 | `erp_selling` | SEL-01-002, FRM-04-002 | Default global: crates/erp_selling/src/settings.rs, tests/settings.rs (memory+PG). Belum: property setter on_update dan peringatan price list. |

## SEL-04 Logika inti (engine)

**Kriteria selesai:** Fungsi publik diport dengan unit test; untuk perhitungan uang/stok ada golden test yang dibandingkan dengan output Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SEL-04-001 | dikerjakan | Port `selling/doctype/sales_order/mapper.py` | L | 3 | `erp_selling` | SEL-01-002, TRX-04-001 | Bagian make_delivery_note dan make_sales_invoice dari mapper.py ada di erp_selling::mappers. |
| SEL-04-002 | - | Port `selling/page/point_of_sale/point_of_sale.py` | L | 3 | `erp_selling` | SEL-01-002, TRX-04-001 | 753 baris Python |
| SEL-04-003 | - | Port `selling/doctype/customer/customer_overview.py` | M | 2 | `erp_party` | SEL-01-001 | 529 baris Python |
| SEL-04-004 | - | Port `selling/doctype/quotation/mapper.py` | M | 3 | `erp_selling` | SEL-01-002, TRX-04-001 | 351 baris Python |
| SEL-04-005 | - | Port `selling/page/sales_funnel/sales_funnel.py` | M | 3 | `erp_selling` | SEL-01-002, TRX-04-001 | 215 baris Python |
| SEL-04-006 | - | Port `selling/doctype/customer/mapper.py` | M | 2 | `erp_party` | SEL-01-001 | 195 baris Python |
| SEL-04-007 | - | Port `selling/doctype/sales_order/services/reservation.py` | M | 3 | `erp_selling` | SEL-01-002, TRX-04-001 | 193 baris Python |
| SEL-04-008 | - | Port `selling/doctype/sales_order/services/status.py` | M | 3 | `erp_selling` | SEL-01-002, TRX-04-001 | 193 baris Python |
| SEL-04-009 | - | Port `selling/doctype/sales_order/services/delivery_schedule.py` | M | 3 | `erp_selling` | SEL-01-002, TRX-04-001 | 154 baris Python |
| SEL-04-010 | - | Port 3 file utilitas kecil | S | 3 | `erp_selling` | SEL-01-002 | 138 baris Python |
| SEL-04-011 | - | Port 1 file utilitas kecil | S | 2 | `erp_party` | SEL-01-001 | 30 baris Python |

## SEL-05 Dokumen transaksi

**Kriteria selesai:** Siklus Draft -> Submit -> Cancel -> Amend berjalan; posting GL/stok (bila ada) identik dengan Python pada data uji (differential test); status dokumen sumber ikut ter-update; tes Python diport dan lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SEL-05-001 | - | Transaksi: Installation Note | M | 3 | `erp_selling` | SEL-01-002, FRM-04-002, SEL-04-001, SEL-04-002 | 213 baris controller, 110 baris tes; update status dokumen sumber; child: Installation Note Item |
| SEL-05-002 | - | Transaksi: Product Bundle | M | 3 | `erp_selling` | SEL-01-002, FRM-04-002, SEL-04-001, SEL-04-002 | 304 baris controller, 204 baris tes; child: Product Bundle Item |
| SEL-05-003 | - | Transaksi: Proforma Invoice | M | 3 | `erp_selling` | SEL-01-002, FRM-04-002, SEL-04-001, SEL-04-002 | 354 baris controller, 388 baris tes; child: Proforma Invoice Item |
| SEL-05-004 | - | Transaksi: Quotation | L | 3 | `erp_selling` | SEL-01-002, FRM-04-002, SEL-04-001, SEL-04-002 | 671 baris controller, 1947 baris tes; child: Competitor Detail, Item Wise Tax Detail, Packed Item, Payment Schedule, Pricing Rule Detail, Quotation Item, Quo... |
| SEL-05-005 | dikerjakan | Transaksi: Sales Order | XL | 3 | `erp_selling` | SEL-01-002, FRM-04-002, SEL-04-001, SEL-04-002 | erp_selling::sales_order: validasi, total/pajak, status; delivered_qty/per_delivered dari Delivery Note dan billed_amt/per_billed dari Sales Invoice, batas k... |

## SEL-06 Pemetaan antar dokumen

**Kriteria selesai:** Pemetaan berbasis metadata (dokumen generik), tanpa dependensi crate ke modul sumber; hasil sama dengan `get_mapped_doc` Python untuk data uji.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SEL-06-001 | - | `make_opportunity`: Customer -> Opportunity | S | 2 | `erp_crm` | FRM-04-002, SEL-02-001, CRM-02-008 | Crate ditentukan oleh DocType tujuan |
| SEL-06-002 | - | `make_payment_entry`: Customer -> Payment Entry | S | 3 | `erp_accounts` | FRM-04-002, SEL-02-001, ACC-05-017 | Crate ditentukan oleh DocType tujuan |
| SEL-06-003 | - | `make_quotation`: Customer -> Quotation | S | 3 | `erp_selling` | FRM-04-002, SEL-02-001, SEL-05-004 | Crate ditentukan oleh DocType tujuan |
| SEL-06-004 | - | `make_new_version`: Product Bundle -> Product Bundle | S | 3 | `erp_selling` | FRM-04-002, SEL-05-002 | Crate ditentukan oleh DocType tujuan |
| SEL-06-005 | - | `_make_sales_invoice`: Quotation -> Sales Invoice | S | 3 | `erp_accounts` | FRM-04-002, SEL-05-004, ACC-05-029 | Crate ditentukan oleh DocType tujuan |
| SEL-06-006 | - | `_make_sales_order`: Quotation -> Sales Order | S | 3 | `erp_selling` | FRM-04-002, SEL-05-004, SEL-05-005 | Crate ditentukan oleh DocType tujuan |
| SEL-06-007 | - | `make_revision`: Quotation -> Quotation | S | 3 | `erp_selling` | FRM-04-002, SEL-05-004 | Crate ditentukan oleh DocType tujuan |
| SEL-06-008 | - | `create_pick_list`: Sales Order -> Pick List | S | 3 | `erp_stock` | FRM-04-002, SEL-05-005, STK-05-007 | Crate ditentukan oleh DocType tujuan |
| SEL-06-009 | - | `get_mapped_subcontracting_inward_order`: Sales Order -> Subcontracting Inward Order | S | 4 | `erp_subcontracting` | FRM-04-002, SEL-05-005, SUB-05-001 | Crate ditentukan oleh DocType tujuan |
| SEL-06-010 | dikerjakan | `make_delivery_note`: Sales Order -> ? | S | 3 | `erp_selling` | FRM-04-002, SEL-05-005 | make_delivery_note diport (erp_selling::mappers, tes so_mappers.rs, CI hijau). Ditolak: target_doc, for_reserved_stock dengan reservasi terbuka, Product Bundle. |
| SEL-06-011 | - | `make_maintenance_schedule`: Sales Order -> Maintenance Schedule | S | 5 | `erp_maintenance` | FRM-04-002, SEL-05-005, MNT-05-001 | Crate ditentukan oleh DocType tujuan |
| SEL-06-012 | - | `make_maintenance_visit`: Sales Order -> Maintenance Visit | S | 5 | `erp_maintenance` | FRM-04-002, SEL-05-005, MNT-05-002 | Crate ditentukan oleh DocType tujuan |
| SEL-06-013 | - | `make_material_request`: Sales Order -> Material Request | S | 3 | `erp_stock` | FRM-04-002, SEL-05-005, STK-05-005 | Crate ditentukan oleh DocType tujuan |
| SEL-06-014 | - | `make_project`: Sales Order -> Project | S | 4 | `erp_projects` | FRM-04-002, SEL-05-005, PRJ-02-003 | Crate ditentukan oleh DocType tujuan |
| SEL-06-015 | - | `make_purchase_order`: Sales Order -> Purchase Order | S | 3 | `erp_buying` | FRM-04-002, SEL-05-005, BUY-05-001 | Crate ditentukan oleh DocType tujuan |
| SEL-06-016 | dikerjakan | `make_sales_invoice`: Sales Order -> Sales Invoice | S | 3 | `erp_accounts` | FRM-04-002, SEL-05-005, ACC-05-029 | make_sales_invoice diport (sisa tagihan, kelonggaran, debit_to, uang muka, termin; CI hijau). Ditolak: target_doc, Product Bundle, SO subkontrak. |

## SEL-07 Laporan

**Kriteria selesai:** Filter, kolom, dan total sama dengan laporan Python pada data uji yang sama.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SEL-07-001 | - | Laporan (Script Report): Address And Contacts | M | 3 | `erp_selling` | FRM-08-001 | 198 baris Python, 26 baris JS filter; DocType acuan: Address |
| SEL-07-002 | - | Laporan (Script Report): Available Stock for Packing Items | M | 3 | `erp_selling` | FRM-08-001, SEL-05-002 | 165 baris Python, 14 baris JS filter; DocType acuan: Product Bundle |
| SEL-07-003 | - | Laporan (Script Report): Customer Acquisition and Loyalty | M | 3 | `erp_selling` | FRM-08-001, SEL-02-001 | 237 baris Python, 44 baris JS filter; DocType acuan: Customer |
| SEL-07-004 | - | Laporan (Script Report): Customer Credit Balance | S | 3 | `erp_selling` | FRM-08-001, SEL-02-001 | 109 baris Python, 21 baris JS filter; DocType acuan: Customer |
| SEL-07-005 | - | Laporan (Script Report): Customer-wise Item Price | M | 3 | `erp_selling` | FRM-08-001, SEL-02-001 | 134 baris Python, 26 baris JS filter; DocType acuan: Customer |
| SEL-07-006 | - | Laporan (Script Report): Customers Without Any Sales Transactions | S | 3 | `erp_selling` | FRM-08-001, SEL-02-001 | 75 baris Python, 13 baris JS filter; DocType acuan: Customer |
| SEL-07-007 | - | Laporan (Script Report): Inactive Customers | M | 3 | `erp_selling` | FRM-08-001, SEL-05-005 | 219 baris Python, 20 baris JS filter; DocType acuan: Sales Order |
| SEL-07-008 | - | Laporan (Script Report): Item-wise Sales History | M | 3 | `erp_selling` | FRM-08-001, SEL-05-005 | 294 baris Python, 62 baris JS filter; DocType acuan: Sales Order |
| SEL-07-009 | - | Laporan (Script Report): Lost Quotations | M | 3 | `erp_selling` | FRM-08-001, SEL-05-004 | 172 baris Python, 40 baris JS filter; DocType acuan: Quotation |
| SEL-07-010 | - | Laporan (Script Report): Payment Terms Status for Sales Order | M | 3 | `erp_selling` | FRM-08-001, SEL-05-005 | 374 baris Python, 139 baris JS filter; DocType acuan: Sales Order |
| SEL-07-011 | - | Laporan (Script Report): Pending SO Items For Purchase Request | M | 3 | `erp_selling` | FRM-08-001, SEL-05-005 | 245 baris Python, 38 baris JS filter; DocType acuan: Sales Order |
| SEL-07-012 | - | Laporan (Script Report): Quotation Trends | M | 3 | `erp_selling` | FRM-08-001, SEL-05-004 | 69 baris Python, 4 baris JS filter; DocType acuan: Quotation |
| SEL-07-013 | - | Laporan (Script Report): Sales Analytics | L | 3 | `erp_selling` | FRM-08-001, SEL-05-005 | 617 baris Python, 187 baris JS filter; DocType acuan: Sales Order |
| SEL-07-014 | - | Laporan (Script Report): Sales Order Analysis | L | 3 | `erp_selling` | FRM-08-001, SEL-05-005 | 498 baris Python, 136 baris JS filter; DocType acuan: Sales Order |
| SEL-07-015 | - | Laporan (Script Report): Sales Order Trends | M | 3 | `erp_selling` | FRM-08-001, SEL-05-005 | 69 baris Python, 14 baris JS filter; DocType acuan: Sales Order |
| SEL-07-016 | - | Laporan (Script Report): Sales Partner Commission Summary | M | 3 | `erp_selling` | FRM-08-001, SEL-05-005 | 180 baris Python, 52 baris JS filter; DocType acuan: Sales Order |
| SEL-07-017 | - | Laporan (Script Report): Sales Partner Target Variance based on Item Group | S | 3 | `erp_selling` | FRM-08-001, SEL-05-005 | 11 baris Python, 60 baris JS filter; DocType acuan: Sales Order |
| SEL-07-018 | - | Laporan (Script Report): Sales Partner Transaction Summary | S | 3 | `erp_selling` | FRM-08-001, SEL-05-005 | 87 baris Python, 70 baris JS filter; DocType acuan: Sales Order |
| SEL-07-019 | - | Laporan (Script Report): Sales Person Commission Summary | M | 3 | `erp_selling` | FRM-08-001, SEL-05-005 | 161 baris Python, 51 baris JS filter; DocType acuan: Sales Order |
| SEL-07-020 | - | Laporan (Script Report): Sales Person Target Variance Based On Item Group | S | 3 | `erp_selling` | FRM-08-001, SEL-05-005 | 11 baris Python, 60 baris JS filter; DocType acuan: Sales Order |
| SEL-07-021 | - | Laporan (Script Report): Sales Person-wise Transaction Summary | M | 3 | `erp_selling` | FRM-08-001, SEL-05-005 | 274 baris Python, 70 baris JS filter; DocType acuan: Sales Order |
| SEL-07-022 | - | Laporan (Script Report): Territory Target Variance Based On Item Group | S | 3 | `erp_selling` | FRM-08-001, SEL-05-005 | 11 baris Python, 60 baris JS filter; DocType acuan: Sales Order |
| SEL-07-023 | - | Laporan (Script Report): Territory-wise Sales | M | 3 | `erp_selling` | FRM-08-001, CRM-02-008 | 246 baris Python, 23 baris JS filter; DocType acuan: Opportunity |

## SEL-08 Job terjadwal dan event

**Kriteria selesai:** Terdaftar di scheduler/event bus `frappe_core`; idempoten bila diulang; dicatat di log job.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SEL-08-001 | - | Job daily_maintenance: `erpnext.selling.doctype.quotation.quotation.set_expired_status` | S | 3 | `erp_selling` | FRM-07-002 | - |

## SEL-09 Endpoint API

**Kriteria selesai:** Kontrak request/response terdokumentasi; permission dicek; tes API lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SEL-09-001 | - | Endpoint API di `selling/doctype/customer/customer.py` (4) | S | 2 | `erp_party` | FRM-06-002 | get_customer_group_details, get_customer_primary, get_loyalty_programs, send_emails |
| SEL-09-002 | - | Endpoint API di `selling/doctype/customer/customer_overview.py` (4) | S | 2 | `erp_party` | FRM-06-002 | get_customer_companies, get_customer_overview, get_customer_receivables, get_customer_transactions |
| SEL-09-003 | - | Endpoint API di `selling/doctype/party_specific_item/party_specific_item.py` (3) | S | 3 | `erp_selling` | FRM-06-002 | get_frequently_ordered_items, get_party_specific_items, party_item_query |
| SEL-09-004 | - | Endpoint API di `selling/doctype/product_bundle/product_bundle.py` (1) | S | 3 | `erp_selling` | FRM-06-002 | get_new_item_code |
| SEL-09-005 | - | Endpoint API di `selling/doctype/proforma_invoice/proforma_invoice.py` (3) | S | 3 | `erp_selling` | FRM-06-002 | get_sales_order_items, make_proforma_invoice, send_proforma_email |
| SEL-09-006 | - | Endpoint API di `selling/doctype/quotation/mapper.py` (2) | S | 3 | `erp_selling` | FRM-06-002 | make_sales_invoice, make_sales_order |
| SEL-09-007 | - | Endpoint API di `selling/doctype/quotation/quotation.py` (2) | S | 3 | `erp_selling` | FRM-06-002 | declare_enquiry_lost, get_open_count |
| SEL-09-008 | - | Endpoint API di `selling/doctype/sales_order/mapper.py` (5) | S | 3 | `erp_selling` | FRM-06-002 | make_inter_company_purchase_order, make_production_plan, make_raw_material_request, make_subcontracting_inward_order, make_work_orders |
| SEL-09-009 | - | Endpoint API di `selling/doctype/sales_order/sales_order.py` (12) | M | 3 | `erp_selling` | FRM-06-002 | cancel_stock_reservation_entries, close_or_unclose_sales_orders, create_delivery_schedule, create_stock_reservation_entries, get_delivery_schedule, get_event... |
| SEL-09-010 | - | Endpoint API di `selling/doctype/sms_center/sms_center.py` (2) | S | 3 | `erp_selling` | FRM-06-002 | create_receiver_list, send_sms |
| SEL-09-011 | - | Endpoint API di `selling/page/point_of_sale/point_of_sale.py` (12) | M | 3 | `erp_selling` | FRM-06-002 | check_opening_entry, create_opening_voucher, get_customer_recent_transactions, get_items, get_parent_item_group, get_past_order_list, get_pos_profile_data, g... |
| SEL-09-012 | - | Endpoint API di `selling/page/sales_funnel/sales_funnel.py` (5) | S | 3 | `erp_selling` | FRM-06-002 | get_funnel_data, get_opp_by_utm_campaign, get_opp_by_utm_medium, get_opp_by_utm_source, get_pipeline_data |
| SEL-09-013 | - | Endpoint API di `selling/report/payment_terms_status_for_sales_order/payment_terms_status_for_sales_order.py` (1) | S | 3 | `erp_selling` | FRM-06-002 | get_customers_or_items |

## SEL-10 UI (bergantung keputusan frontend)

**Kriteria selesai:** Form/list berfungsi setara dengan JS lama sesuai keputusan frontend.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SEL-10-001 | - | UI form/list: Customer | M | 2 | `erp_party` | FRM-01-003 | 358 baris JS |
| SEL-10-002 | - | UI form/list: Delivery Schedule Item | S | 3 | `erp_selling` | FRM-01-003 | 8 baris JS |
| SEL-10-003 | - | UI form/list: Installation Note | S | 3 | `erp_selling` | FRM-01-003 | 84 baris JS |
| SEL-10-004 | - | UI form/list: Party Specific Item | S | 3 | `erp_selling` | FRM-01-003 | 8 baris JS |
| SEL-10-005 | - | UI form/list: Product Bundle | S | 3 | `erp_selling` | FRM-01-003 | 56 baris JS |
| SEL-10-006 | - | UI form/list: Proforma Invoice | S | 3 | `erp_selling` | FRM-01-003 | 8 baris JS |
| SEL-10-007 | - | UI form/list: Quotation | M | 3 | `erp_selling` | FRM-01-003 | 501 baris JS |
| SEL-10-008 | - | UI form/list: SMS Center | S | 3 | `erp_selling` | FRM-01-003 | 17 baris JS |
| SEL-10-009 | - | UI form/list: Sales Order | XL | 3 | `erp_selling` | FRM-01-003 | 2131 baris JS |
| SEL-10-010 | - | UI form/list: Sales Partner Type | S | 3 | `erp_selling` | FRM-01-003 | 6 baris JS |
| SEL-10-011 | - | UI form/list: Selling Settings | S | 3 | `erp_selling` | FRM-01-003 | 61 baris JS |

## SEL-11 Uji integrasi dan penerimaan modul

**Kriteria selesai:** Alur bisnis utama modul berjalan ujung ke ujung di Rust dan hasilnya cocok dengan ERPNext Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SEL-11-001 | - | Uji alur ujung ke ujung modul Selling (differential test vs ERPNext Python) | M | 5 | `erp_maintenance` | SEL-05-001, SEL-05-002, SEL-05-003, SEL-06-001, SEL-06-002, SEL-06-003, FRM-11-001 | - |
