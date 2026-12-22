# M16. Telephony

Analisis modul: [../modules/16-telephony.md](../modules/16-telephony.md).  
Crate: `erp_telephony` (fase 5).  
Butuh crate lain selesai lebih dulu: `frappe_core`, `erp_crm`.

**Jumlah tugas:** 13  
**Selesai:** 2 tugas, 2 dari 17 poin  
**Total poin relatif:** 17  
**Sebaran ukuran:** S 11, M 2

| Paket | Nama | Tugas | Poin |
|---|---|---|---|
| TEL-01 | Model dan skema | 1 | 1 |
| TEL-02 | Master data | 3 | 5 |
| TEL-05 | Dokumen transaksi | 1 | 1 |
| TEL-08 | Job terjadwal dan event | 2 | 2 |
| TEL-09 | Endpoint API | 1 | 1 |
| TEL-10 | UI (bergantung keputusan frontend) | 4 | 4 |
| TEL-11 | Uji integrasi dan penerimaan modul | 1 | 3 |

## TEL-01 Model dan skema

**Kriteria selesai:** Struct Rust dibangkitkan dari JSON DocType (termasuk child table); tabel kompatibel dengan skema `tab<DocType>`; round-trip baca/tulis lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| TEL-01-001 | selesai | Model 5 DocType (1 child table) untuk `erp_telephony` | S | 5 | `erp_telephony` | FRM-02-002, FRM-03-002 | Struct dibangkitkan di crates/erp_telephony/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |

## TEL-02 Master data

**Kriteria selesai:** Validasi, naming, default, dan permission sama dengan Python; hook controller diport; tes Python DocType ini diport dan lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| TEL-02-001 | - | Master: Call Log | M | 5 | `erp_telephony` | TEL-01-001, FRM-04-002 | 339 baris controller, 372 baris tes |
| TEL-02-002 | selesai | Master: Incoming Call Settings | S | 5 | `erp_telephony` | TEL-01-001, FRM-04-002 | Logika controller Python diport penuh: crates/erp_telephony/src/masters.rs; test tests/masters.rs (memory+PG). |
| TEL-02-003 | - | Master: Voice Call Settings | S | 5 | `erp_telephony` | TEL-01-001, FRM-04-002 | 57 baris controller, 87 baris tes |

## TEL-05 Dokumen transaksi

**Kriteria selesai:** Siklus Draft -> Submit -> Cancel -> Amend berjalan; posting GL/stok (bila ada) identik dengan Python pada data uji (differential test); status dokumen sumber ikut ter-update; tes Python diport dan lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| TEL-05-001 | - | Transaksi: Telephony Call Type | S | 5 | `erp_telephony` | TEL-01-001, FRM-04-002 | 21 baris controller, 67 baris tes |

## TEL-08 Job terjadwal dan event

**Kriteria selesai:** Terdaftar di scheduler/event bus `frappe_core`; idempoten bila diulang; dicatat di log job.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| TEL-08-001 | - | Event `Contact`.on_update -> `erpnext.telephony.doctype.call_log.call_log.link_existing_conversations` | S | 5 | `erp_telephony` | FRM-04-005 | - |
| TEL-08-002 | - | Event `Lead`.on_update -> `erpnext.telephony.doctype.call_log.call_log.link_existing_conversations` | S | 5 | `erp_telephony` | FRM-04-005 | - |

## TEL-09 Endpoint API

**Kriteria selesai:** Kontrak request/response terdokumentasi; permission dicek; tes API lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| TEL-09-001 | - | Endpoint API di `telephony/doctype/call_log/call_log.py` (1) | S | 5 | `erp_telephony` | FRM-06-002 | add_call_summary_and_call_type |

## TEL-10 UI (bergantung keputusan frontend)

**Kriteria selesai:** Form/list berfungsi setara dengan JS lama sesuai keputusan frontend.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| TEL-10-001 | - | UI form/list: Call Log | S | 5 | `erp_telephony` | FRM-01-003 | 22 baris JS |
| TEL-10-002 | - | UI form/list: Incoming Call Settings | S | 5 | `erp_telephony` | FRM-01-003 | 103 baris JS |
| TEL-10-003 | - | UI form/list: Telephony Call Type | S | 5 | `erp_telephony` | FRM-01-003 | 7 baris JS |
| TEL-10-004 | - | UI form/list: Voice Call Settings | S | 5 | `erp_telephony` | FRM-01-003 | 7 baris JS |

## TEL-11 Uji integrasi dan penerimaan modul

**Kriteria selesai:** Alur bisnis utama modul berjalan ujung ke ujung di Rust dan hasilnya cocok dengan ERPNext Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| TEL-11-001 | - | Uji alur ujung ke ujung modul Telephony (differential test vs ERPNext Python) | M | 5 | `erp_telephony` | TEL-05-001, FRM-11-001 | - |
