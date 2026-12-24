# M05. Buying

Analisis modul: [../modules/05-buying.md](../modules/05-buying.md).  
Crate: `erp_party` (fase 2), `erp_accounts` (fase 3), `erp_buying` (fase 3), `erp_selling` (fase 3), `erp_stock` (fase 3), `erp_subcontracting` (fase 4).  
Butuh crate lain selesai lebih dulu: `frappe_core`, `erp_accounts_core`, `erp_setup`, `erp_stock_core`, `erp_crm`, `erp_transactions`, `erp_manufacturing`.

**Jumlah tugas:** 64  
**Selesai:** 5 tugas, 12 dari 155 poin  
**Total poin relatif:** 155  
**Sebaran ukuran:** S 37, M 22, L 4, XL 1

| Paket | Nama | Tugas | Poin |
|---|---|---|---|
| BUY-01 | Model dan skema | 3 | 10 |
| BUY-02 | Master data | 5 | 16 |
| BUY-03 | Settings | 1 | 3 |
| BUY-04 | Logika inti (engine) | 9 | 21 |
| BUY-05 | Dokumen transaksi | 4 | 34 |
| BUY-06 | Pemetaan antar dokumen | 9 | 9 |
| BUY-07 | Laporan | 10 | 24 |
| BUY-08 | Job terjadwal dan event | 2 | 2 |
| BUY-09 | Endpoint API | 10 | 10 |
| BUY-10 | UI (bergantung keputusan frontend) | 10 | 23 |
| BUY-11 | Uji integrasi dan penerimaan modul | 1 | 3 |

## BUY-01 Model dan skema

**Kriteria selesai:** Struct Rust dibangkitkan dari JSON DocType (termasuk child table); tabel kompatibel dengan skema `tab<DocType>`; round-trip baca/tulis lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| BUY-01-001 | selesai | Model 2 DocType (1 child table) untuk `erp_party` | S | 2 | `erp_party` | FRM-02-002, FRM-03-002 | Struct dibangkitkan di crates/erp_party/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| BUY-01-002 | selesai | Model 16 DocType (7 child table) untuk `erp_buying` | L | 3 | `erp_buying` | FRM-02-002, FRM-03-002 | Struct dibangkitkan di crates/erp_buying/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| BUY-01-003 | selesai | Model 1 DocType (1 child table) untuk `erp_accounts` | S | 3 | `erp_accounts` | FRM-02-002, FRM-03-002 | Struct dibangkitkan di crates/erp_accounts/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |

## BUY-02 Master data

**Kriteria selesai:** Validasi, naming, default, dan permission sama dengan Python; hook controller diport; tes Python DocType ini diport dan lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| BUY-02-001 | dikerjakan | Master: Supplier | M | 2 | `erp_party` | BUY-01-001, FRM-04-002 | Penamaan, grup, akun per company, pihak internal: crates/erp_party/src/party.rs; test crates/erp_party/tests/party.rs (memory+PG). Belum: kontak/alamat, port... |
| BUY-02-002 | - | Master: Supplier Scorecard | M | 3 | `erp_buying` | BUY-01-002, FRM-04-002 | 452 baris controller, 388 baris tes; child: Supplier Scorecard Scoring Criteria, Supplier Scorecard Scoring Standing |
| BUY-02-003 | - | Master: Supplier Scorecard Criteria | S | 3 | `erp_buying` | BUY-01-002, FRM-04-002 | 84 baris controller, 58 baris tes |
| BUY-02-004 | selesai | Master: Supplier Scorecard Standing | S | 3 | `erp_buying` | BUY-01-002, FRM-04-002 | Tanpa logika tulis di Python; penamaan, field wajib, baca, hapus diuji: crates/erp_buying/tests/plain.rs (memory+PG). |
| BUY-02-005 | - | Master: Supplier Scorecard Variable | L | 3 | `erp_buying` | BUY-01-002, FRM-04-002 | 546 baris controller, 264 baris tes |

## BUY-03 Settings

**Kriteria selesai:** Nilai default dan validasi sama dengan Python; dibaca lewat API settings `frappe_core`.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| BUY-03-001 | dikerjakan | Settings: Buying Settings | M | 3 | `erp_buying` | BUY-01-002, FRM-04-002 | Validasi: crates/erp_buying/src/settings.rs, tests/settings.rs (memory+PG). Belum: property setter naming series Supplier. |

## BUY-04 Logika inti (engine)

**Kriteria selesai:** Fungsi publik diport dengan unit test; untuk perhitungan uang/stok ada golden test yang dibandingkan dengan output Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| BUY-04-001 | - | Port `buying/doctype/supplier/supplier_overview.py` | M | 2 | `erp_party` | BUY-01-001 | 561 baris Python |
| BUY-04-002 | - | Port `buying/doctype/purchase_order/mapper.py` | M | 3 | `erp_buying` | BUY-01-002, TRX-04-001 | 334 baris Python |
| BUY-04-003 | - | Port `buying/doctype/request_for_quotation/mapper.py` | M | 3 | `erp_buying` | BUY-01-002, TRX-04-001 | 237 baris Python |
| BUY-04-004 | - | Port `buying/utils.py` | M | 3 | `erp_buying` | BUY-01-002, TRX-04-001 | 231 baris Python |
| BUY-04-005 | - | Port `buying/doctype/purchase_order/services/subcontracting.py` | M | 3 | `erp_buying` | BUY-01-002, TRX-04-001 | 153 baris Python |
| BUY-04-006 | - | Port `buying/doctype/supplier_quotation/mapper.py` | S | 3 | `erp_buying` | BUY-01-002, TRX-04-001 | 141 baris Python |
| BUY-04-007 | - | Port `buying/doctype/purchase_order/services/drop_ship.py` | S | 3 | `erp_buying` | BUY-01-002, TRX-04-001 | 101 baris Python |
| BUY-04-008 | - | Port 5 file utilitas kecil | M | 3 | `erp_buying` | BUY-01-002 | 152 baris Python |
| BUY-04-009 | - | Port 2 file utilitas kecil | S | 2 | `erp_party` | BUY-01-001 | 71 baris Python |

## BUY-05 Dokumen transaksi

**Kriteria selesai:** Siklus Draft -> Submit -> Cancel -> Amend berjalan; posting GL/stok (bila ada) identik dengan Python pada data uji (differential test); status dokumen sumber ikut ter-update; tes Python diport dan lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| BUY-05-001 | dikerjakan | Transaksi: Purchase Order | XL | 3 | `erp_buying` | BUY-01-002, FRM-04-002, BUY-04-002, BUY-04-003 | erp_buying::purchase_order: validasi, total/pajak, status; received_qty/per_received dari Purchase Receipt dan per_billed dari Purchase Invoice, batas kelebi... |
| BUY-05-002 | - | Transaksi: Request for Quotation | L | 3 | `erp_buying` | BUY-01-002, FRM-04-002, BUY-04-002, BUY-04-003 | 561 baris controller, 784 baris tes; child: Request for Quotation Item, Request for Quotation Supplier |
| BUY-05-003 | - | Transaksi: Supplier Quotation | M | 3 | `erp_buying` | BUY-01-002, FRM-04-002, BUY-04-002, BUY-04-003 | 287 baris controller, 634 baris tes; update status dokumen sumber; child: Item Wise Tax Detail, Pricing Rule Detail, Purchase Taxes and Charges, Supplier Quo... |
| BUY-05-004 | - | Transaksi: Supplier Scorecard Period | M | 3 | `erp_buying` | BUY-01-002, FRM-04-002, BUY-04-002, BUY-04-003 | 215 baris controller, 197 baris tes; child: Supplier Scorecard Scoring Criteria, Supplier Scorecard Scoring Variable |

## BUY-06 Pemetaan antar dokumen

**Kriteria selesai:** Pemetaan berbasis metadata (dokumen generik), tanpa dependensi crate ke modul sumber; hasil sama dengan `get_mapped_doc` Python untuk data uji.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| BUY-06-001 | - | `get_item_from_material_requests_based_on_supplier`: Material Request -> Request for Quotation | S | 3 | `erp_buying` | FRM-04-002, STK-05-005, BUY-05-002 | Crate ditentukan oleh DocType tujuan |
| BUY-06-002 | dikerjakan | `get_mapped_purchase_invoice`: Purchase Order -> ? | S | 3 | `erp_buying` | FRM-04-002, BUY-05-001 | make_purchase_invoice PO -> PI diport, CI hijau. Subkontrak ditolak; PI dari PO yang sudah diterima ditolak controller PI (FIFO belum). |
| BUY-06-003 | - | `get_mapped_subcontracting_order`: Purchase Order -> Subcontracting Order | S | 4 | `erp_subcontracting` | FRM-04-002, BUY-05-001, SUB-05-002 | Crate ditentukan oleh DocType tujuan |
| BUY-06-004 | selesai | `make_purchase_receipt`: Purchase Order -> Purchase Receipt | S | 3 | `erp_stock` | FRM-04-002, BUY-05-001, STK-05-008 | make_purchase_receipt PO -> PR di erp_buying::mappers, tes po_mappers.rs, CI hijau. Order subkontrak ditolak (SUB-06-001). |
| BUY-06-005 | - | `make_supplier_quotation_from_rfq`: Request for Quotation -> Supplier Quotation | S | 3 | `erp_buying` | FRM-04-002, BUY-05-002, BUY-05-003 | Crate ditentukan oleh DocType tujuan |
| BUY-06-006 | - | `make_purchase_invoice`: Supplier Quotation -> Purchase Invoice | S | 3 | `erp_accounts` | FRM-04-002, BUY-05-003, ACC-05-026 | Crate ditentukan oleh DocType tujuan |
| BUY-06-007 | - | `make_purchase_order`: Supplier Quotation -> Purchase Order | S | 3 | `erp_buying` | FRM-04-002, BUY-05-003, BUY-05-001 | Crate ditentukan oleh DocType tujuan |
| BUY-06-008 | - | `make_quotation`: Supplier Quotation -> Quotation | S | 3 | `erp_selling` | FRM-04-002, BUY-05-003, SEL-05-004 | Crate ditentukan oleh DocType tujuan |
| BUY-06-009 | - | `make_supplier_scorecard`: Supplier Scorecard -> Supplier Scorecard Period | S | 3 | `erp_buying` | FRM-04-002, BUY-02-002, BUY-05-004 | Crate ditentukan oleh DocType tujuan |

## BUY-07 Laporan

**Kriteria selesai:** Filter, kolom, dan total sama dengan laporan Python pada data uji yang sama.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| BUY-07-001 | - | Laporan (Script Report): Item-wise Purchase History | M | 3 | `erp_buying` | FRM-08-001, BUY-05-001 | 295 baris Python, 62 baris JS filter; DocType acuan: Purchase Order |
| BUY-07-002 | - | Laporan (Script Report): Procurement Tracker | M | 3 | `erp_buying` | FRM-08-001, BUY-05-001 | 377 baris Python, 47 baris JS filter; DocType acuan: Purchase Order |
| BUY-07-003 | - | Laporan (Script Report): Purchase Analytics | S | 3 | `erp_buying` | FRM-08-001, BUY-05-001 | 12 baris Python, 169 baris JS filter; DocType acuan: Purchase Order |
| BUY-07-004 | - | Laporan (Script Report): Purchase Order Analysis | M | 3 | `erp_buying` | FRM-08-001, BUY-05-001 | 415 baris Python, 129 baris JS filter; DocType acuan: Purchase Order |
| BUY-07-005 | - | Laporan (Script Report): Purchase Order Trends | M | 3 | `erp_buying` | FRM-08-001, BUY-05-001 | 70 baris Python, 14 baris JS filter; DocType acuan: Purchase Order |
| BUY-07-006 | - | Laporan (Script Report): Requested Items to Order and Receive | M | 3 | `erp_stock` | FRM-08-001, STK-05-005 | 298 baris Python, 75 baris JS filter; DocType acuan: Material Request |
| BUY-07-007 | - | Laporan (Script Report): Subcontract Order Summary | M | 4 | `erp_subcontracting` | FRM-08-001, SUB-05-002 | 163 baris Python, 34 baris JS filter; DocType acuan: Subcontracting Order |
| BUY-07-008 | - | Laporan (Script Report): Subcontracted Item To Be Received | S | 4 | `erp_subcontracting` | FRM-08-001, SUB-05-002 | 104 baris Python, 28 baris JS filter; DocType acuan: Subcontracting Order |
| BUY-07-009 | - | Laporan (Script Report): Subcontracted Raw Materials To Be Transferred | S | 4 | `erp_subcontracting` | FRM-08-001, SUB-05-002 | 93 baris Python, 28 baris JS filter; DocType acuan: Subcontracting Order |
| BUY-07-010 | - | Laporan (Script Report): Supplier Quotation Comparison | M | 3 | `erp_buying` | FRM-08-001, BUY-05-003 | 346 baris Python, 222 baris JS filter; DocType acuan: Supplier Quotation |

## BUY-08 Job terjadwal dan event

**Kriteria selesai:** Terdaftar di scheduler/event bus `frappe_core`; idempoten bila diulang; dicatat di log job.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| BUY-08-001 | - | Job daily_maintenance: `erpnext.buying.doctype.supplier_scorecard.supplier_scorecard.refresh_scorecards` | S | 3 | `erp_buying` | FRM-07-002 | - |
| BUY-08-002 | - | Job daily_maintenance: `erpnext.buying.doctype.supplier_quotation.supplier_quotation.set_expired_status` | S | 3 | `erp_buying` | FRM-07-002 | - |

## BUY-09 Endpoint API

**Kriteria selesai:** Kontrak request/response terdokumentasi; permission dicek; tes API lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| BUY-09-001 | - | Endpoint API di `buying/doctype/purchase_order/mapper.py` (3) | S | 3 | `erp_buying` | FRM-06-002 | make_inter_company_sales_order, make_purchase_invoice, make_subcontracting_order |
| BUY-09-002 | - | Endpoint API di `buying/doctype/purchase_order/purchase_order.py` (4) | S | 3 | `erp_buying` | FRM-06-002 | close_or_unclose_purchase_orders, get_last_purchase_rate, update_dropship_received_qty, update_status |
| BUY-09-003 | - | Endpoint API di `buying/doctype/request_for_quotation/mapper.py` (1) | S | 3 | `erp_buying` | FRM-06-002 | create_supplier_quotation |
| BUY-09-004 | - | Endpoint API di `buying/doctype/request_for_quotation/request_for_quotation.py` (5) | S | 3 | `erp_buying` | FRM-06-002 | get_pdf, get_rfq_containing_supplier, get_supplier_email_preview, get_supplier_tag, send_supplier_emails |
| BUY-09-005 | - | Endpoint API di `buying/doctype/supplier/supplier.py` (2) | S | 2 | `erp_party` | FRM-06-002 | get_supplier_group_details, get_supplier_primary |
| BUY-09-006 | - | Endpoint API di `buying/doctype/supplier/supplier_overview.py` (4) | S | 2 | `erp_party` | FRM-06-002 | get_supplier_companies, get_supplier_overview, get_supplier_payables, get_supplier_transactions |
| BUY-09-007 | - | Endpoint API di `buying/doctype/supplier_scorecard_criteria/supplier_scorecard_criteria.py` (1) | S | 3 | `erp_buying` | FRM-06-002 | get_criteria_list |
| BUY-09-008 | - | Endpoint API di `buying/doctype/supplier_scorecard_standing/supplier_scorecard_standing.py` (2) | S | 3 | `erp_buying` | FRM-06-002 | get_scoring_standing, get_standings_list |
| BUY-09-009 | - | Endpoint API di `buying/report/supplier_quotation_comparison/supplier_quotation_comparison.py` (1) | S | 3 | `erp_buying` | FRM-06-002 | set_default_supplier |
| BUY-09-010 | - | Endpoint API di `buying/utils.py` (1) | S | 3 | `erp_buying` | FRM-06-002 | get_linked_material_requests |

## BUY-10 UI (bergantung keputusan frontend)

**Kriteria selesai:** Form/list berfungsi setara dengan JS lama sesuai keputusan frontend.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| BUY-10-001 | - | UI form/list: Buying Settings | S | 3 | `erp_buying` | FRM-01-003 | 87 baris JS |
| BUY-10-002 | - | UI form/list: Purchase Order | L | 3 | `erp_buying` | FRM-01-003 | 934 baris JS |
| BUY-10-003 | - | UI form/list: Request for Quotation | M | 3 | `erp_buying` | FRM-01-003 | 588 baris JS |
| BUY-10-004 | - | UI form/list: Supplier | M | 2 | `erp_party` | FRM-01-003 | 323 baris JS |
| BUY-10-005 | - | UI form/list: Supplier Quotation | M | 3 | `erp_buying` | FRM-01-003 | 156 baris JS |
| BUY-10-006 | - | UI form/list: Supplier Scorecard | S | 3 | `erp_buying` | FRM-01-003 | 97 baris JS |
| BUY-10-007 | - | UI form/list: Supplier Scorecard Criteria | S | 3 | `erp_buying` | FRM-01-003 | 6 baris JS |
| BUY-10-008 | - | UI form/list: Supplier Scorecard Period | S | 3 | `erp_buying` | FRM-01-003 | 13 baris JS |
| BUY-10-009 | - | UI form/list: Supplier Scorecard Standing | S | 3 | `erp_buying` | FRM-01-003 | 6 baris JS |
| BUY-10-010 | - | UI form/list: Supplier Scorecard Variable | S | 3 | `erp_buying` | FRM-01-003 | 6 baris JS |

## BUY-11 Uji integrasi dan penerimaan modul

**Kriteria selesai:** Alur bisnis utama modul berjalan ujung ke ujung di Rust dan hasilnya cocok dengan ERPNext Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| BUY-11-001 | - | Uji alur ujung ke ujung modul Buying (differential test vs ERPNext Python) | M | 4 | `erp_subcontracting` | BUY-05-001, BUY-05-002, BUY-05-003, BUY-06-001, BUY-06-002, BUY-06-003, FRM-11-001 | - |
