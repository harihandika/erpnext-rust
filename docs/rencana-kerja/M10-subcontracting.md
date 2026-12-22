# M10. Subcontracting

Analisis modul: [../modules/10-subcontracting.md](../modules/10-subcontracting.md).  
Crate: `erp_stock` (fase 3), `erp_subcontracting` (fase 4).  
Butuh crate lain selesai lebih dulu: `frappe_core`, `erp_accounts_core`, `erp_setup`, `erp_stock_core`, `erp_party`, `erp_transactions`, `erp_buying`, `erp_manufacturing`.

**Jumlah tugas:** 27  
**Selesai:** 1 tugas, 3 dari 105 poin  
**Total poin relatif:** 105  
**Sebaran ukuran:** S 16, M 7, L 1, XL 3

| Paket | Nama | Tugas | Poin |
|---|---|---|---|
| SUB-01 | Model dan skema | 1 | 3 |
| SUB-02 | Master data | 1 | 3 |
| SUB-04 | Logika inti (engine) | 3 | 7 |
| SUB-05 | Dokumen transaksi | 3 | 60 |
| SUB-06 | Pemetaan antar dokumen | 6 | 6 |
| SUB-07 | Laporan | 3 | 3 |
| SUB-09 | Endpoint API | 5 | 5 |
| SUB-10 | UI (bergantung keputusan frontend) | 4 | 15 |
| SUB-11 | Uji integrasi dan penerimaan modul | 1 | 3 |

## SUB-01 Model dan skema

**Kriteria selesai:** Struct Rust dibangkitkan dari JSON DocType (termasuk child table); tabel kompatibel dengan skema `tab<DocType>`; round-trip baca/tulis lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SUB-01-001 | selesai | Model 13 DocType (9 child table) untuk `erp_subcontracting` | M | 4 | `erp_subcontracting` | FRM-02-002, FRM-03-002 | Struct dibangkitkan di crates/erp_subcontracting/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |

## SUB-02 Master data

**Kriteria selesai:** Validasi, naming, default, dan permission sama dengan Python; hook controller diport; tes Python DocType ini diport dan lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SUB-02-001 | - | Master: Subcontracting BOM | M | 4 | `erp_subcontracting` | SUB-01-001, FRM-04-002 | 243 baris controller, 137 baris tes |

## SUB-04 Logika inti (engine)

**Kriteria selesai:** Fungsi publik diport dengan unit test; untuk perhitungan uang/stok ada golden test yang dibandingkan dengan output Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SUB-04-001 | - | Port `subcontracting/doctype/subcontracting_receipt/mapper.py` | M | 4 | `erp_subcontracting` | SUB-01-001, TRX-04-001 | 326 baris Python |
| SUB-04-002 | - | Port `subcontracting/doctype/subcontracting_receipt/services/gl_composer.py` | M | 4 | `erp_subcontracting` | SUB-01-001, TRX-04-001 | 303 baris Python |
| SUB-04-003 | - | Port 3 file utilitas kecil | S | 4 | `erp_subcontracting` | SUB-01-001 | 64 baris Python |

## SUB-05 Dokumen transaksi

**Kriteria selesai:** Siklus Draft -> Submit -> Cancel -> Amend berjalan; posting GL/stok (bila ada) identik dengan Python pada data uji (differential test); status dokumen sumber ikut ter-update; tes Python diport dan lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SUB-05-001 | - | Transaksi: Subcontracting Inward Order | XL | 4 | `erp_subcontracting` | SUB-01-001, FRM-04-002, SUB-04-001, SUB-04-002 | 679 baris controller, 2774 baris tes; child: Subcontracting Inward Order Item, Subcontracting Inward Order Received Item, Subcontracting Inward Order Seconda... |
| SUB-05-002 | - | Transaksi: Subcontracting Order | XL | 4 | `erp_subcontracting` | SUB-01-001, FRM-04-002, SUB-04-001, SUB-04-002 | 856 baris controller, 3543 baris tes; child: Landed Cost Taxes and Charges, Subcontracting Order Item, Subcontracting Order Service Item, Subcontracting Orde... |
| SUB-05-003 | - | Transaksi: Subcontracting Receipt | XL | 4 | `erp_subcontracting` | SUB-01-001, FRM-04-002, SUB-04-001, SUB-04-002, TRX-04-005 | 1628 baris controller, 6947 baris tes; posting GL, posting stok, update status dokumen sumber; child: Landed Cost Taxes and Charges, Subcontracting Receipt I... |

## SUB-06 Pemetaan antar dokumen

**Kriteria selesai:** Pemetaan berbasis metadata (dokumen generik), tanpa dependensi crate ke modul sumber; hasil sama dengan `get_mapped_doc` Python untuk data uji.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SUB-06-001 | - | `make_purchase_receipt`: Purchase Order -> Purchase Receipt | S | 3 | `erp_stock` | FRM-04-002, BUY-05-001, STK-05-008 | Crate ditentukan oleh DocType tujuan |
| SUB-06-002 | - | `make_rm_return`: Subcontracting Inward Order -> Stock Entry | S | 4 | `erp_subcontracting` | FRM-04-002, SUB-05-001, STK-05-014 | Crate ditentukan oleh DocType tujuan |
| SUB-06-003 | - | `make_rm_stock_entry_inward`: Subcontracting Inward Order -> Stock Entry | S | 4 | `erp_subcontracting` | FRM-04-002, SUB-05-001, STK-05-014 | Crate ditentukan oleh DocType tujuan |
| SUB-06-004 | - | `make_subcontracting_delivery`: Subcontracting Inward Order -> Stock Entry | S | 4 | `erp_subcontracting` | FRM-04-002, SUB-05-001, STK-05-014 | Crate ditentukan oleh DocType tujuan |
| SUB-06-005 | - | `make_subcontracting_return`: Subcontracting Inward Order -> Stock Entry | S | 4 | `erp_subcontracting` | FRM-04-002, SUB-05-001, STK-05-014 | Crate ditentukan oleh DocType tujuan |
| SUB-06-006 | - | `get_mapped_subcontracting_receipt`: Subcontracting Order -> Subcontracting Receipt | S | 4 | `erp_subcontracting` | FRM-04-002, SUB-05-002, SUB-05-003 | Crate ditentukan oleh DocType tujuan |

## SUB-07 Laporan

**Kriteria selesai:** Filter, kolom, dan total sama dengan laporan Python pada data uji yang sama.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SUB-07-001 | - | Laporan (Script Report): Subcontracted Items To Be Delivered | S | 4 | `erp_subcontracting` | FRM-08-001, SUB-05-001 | 46 baris Python, 3 baris JS filter; DocType acuan: Subcontracting Inward Order |
| SUB-07-002 | - | Laporan (Script Report): Subcontracted Raw Materials To Be Received | S | 4 | `erp_subcontracting` | FRM-08-001, SUB-05-001 | 93 baris Python, 3 baris JS filter; DocType acuan: Subcontracting Inward Order |
| SUB-07-003 | - | Laporan (Script Report): Subcontracting Inward Order Summary | S | 4 | `erp_subcontracting` | FRM-08-001, SUB-05-001 | 121 baris Python, 27 baris JS filter; DocType acuan: Subcontracting Inward Order |

## SUB-09 Endpoint API

**Kriteria selesai:** Kontrak request/response terdokumentasi; permission dicek; tes API lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SUB-09-001 | - | Endpoint API di `subcontracting/doctype/subcontracting_bom/subcontracting_bom.py` (3) | S | 4 | `erp_subcontracting` | FRM-06-002 | finished_good_bom_query, get_subcontracting_boms_for_finished_goods, get_subcontracting_boms_for_service_item |
| SUB-09-002 | - | Endpoint API di `subcontracting/doctype/subcontracting_inward_order/subcontracting_inward_order.py` (2) | S | 4 | `erp_subcontracting` | FRM-06-002 | make_work_order, update_subcontracting_inward_order_status |
| SUB-09-003 | - | Endpoint API di `subcontracting/doctype/subcontracting_order/subcontracting_order.py` (4) | S | 4 | `erp_subcontracting` | FRM-06-002 | cancel_stock_reservation_entries, make_subcontracting_receipt, reserve_raw_materials, update_subcontracting_order_status |
| SUB-09-004 | - | Endpoint API di `subcontracting/doctype/subcontracting_receipt/mapper.py` (2) | S | 4 | `erp_subcontracting` | FRM-06-002 | make_subcontract_return, make_subcontract_return_against_rejected_warehouse |
| SUB-09-005 | - | Endpoint API di `subcontracting/doctype/subcontracting_receipt/subcontracting_receipt.py` (3) | S | 4 | `erp_subcontracting` | FRM-06-002 | get_secondary_items, reset_raw_materials, set_missing_values |

## SUB-10 UI (bergantung keputusan frontend)

**Kriteria selesai:** Form/list berfungsi setara dengan JS lama sesuai keputusan frontend.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SUB-10-001 | - | UI form/list: Subcontracting BOM | S | 4 | `erp_subcontracting` | FRM-01-003 | 34 baris JS |
| SUB-10-002 | - | UI form/list: Subcontracting Inward Order | M | 4 | `erp_subcontracting` | FRM-01-003 | 287 baris JS |
| SUB-10-003 | - | UI form/list: Subcontracting Order | L | 4 | `erp_subcontracting` | FRM-01-003 | 746 baris JS |
| SUB-10-004 | - | UI form/list: Subcontracting Receipt | M | 4 | `erp_subcontracting` | FRM-01-003 | 594 baris JS |

## SUB-11 Uji integrasi dan penerimaan modul

**Kriteria selesai:** Alur bisnis utama modul berjalan ujung ke ujung di Rust dan hasilnya cocok dengan ERPNext Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SUB-11-001 | - | Uji alur ujung ke ujung modul Subcontracting (differential test vs ERPNext Python) | M | 4 | `erp_subcontracting` | SUB-05-001, SUB-05-002, SUB-05-003, SUB-06-001, SUB-06-002, SUB-06-003, FRM-11-001 | - |
