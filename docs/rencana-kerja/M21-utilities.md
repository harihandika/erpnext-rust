# M21. Utilities

Analisis modul: [../modules/21-utilities.md](../modules/21-utilities.md).  
Crate: `erp_party` (fase 2), `erp_utilities` (fase 5).  
Butuh crate lain selesai lebih dulu: `frappe_core`, `erp_accounts_core`, `erp_setup`, `erp_stock_core`.

**Jumlah tugas:** 21  
**Selesai:** 2 tugas, 2 dari 31 poin  
**Total poin relatif:** 31  
**Sebaran ukuran:** S 16, M 5

| Paket | Nama | Tugas | Poin |
|---|---|---|---|
| UTL-01 | Model dan skema | 2 | 2 |
| UTL-02 | Master data | 1 | 3 |
| UTL-03 | Settings | 2 | 2 |
| UTL-04 | Logika inti (engine) | 5 | 11 |
| UTL-07 | Laporan | 1 | 1 |
| UTL-08 | Job terjadwal dan event | 2 | 2 |
| UTL-09 | Endpoint API | 4 | 4 |
| UTL-10 | UI (bergantung keputusan frontend) | 3 | 3 |
| UTL-11 | Uji integrasi dan penerimaan modul | 1 | 3 |

## UTL-01 Model dan skema

**Kriteria selesai:** Struct Rust dibangkitkan dari JSON DocType (termasuk child table); tabel kompatibel dengan skema `tab<DocType>`; round-trip baca/tulis lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| UTL-01-001 | selesai | Model 1 DocType (1 child table) untuk `erp_party` | S | 2 | `erp_party` | FRM-02-002, FRM-03-002 | Struct dibangkitkan di crates/erp_party/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |
| UTL-01-002 | selesai | Model 3 DocType (0 child table) untuk `erp_utilities` | S | 5 | `erp_utilities` | FRM-02-002, FRM-03-002 | Struct dibangkitkan di crates/erp_utilities/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |

## UTL-02 Master data

**Kriteria selesai:** Validasi, naming, default, dan permission sama dengan Python; hook controller diport; tes Python DocType ini diport dan lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| UTL-02-001 | - | Master: Video | M | 5 | `erp_utilities` | UTL-01-002, FRM-04-002 | 206 baris controller, 187 baris tes |

## UTL-03 Settings

**Kriteria selesai:** Nilai default dan validasi sama dengan Python; dibaca lewat API settings `frappe_core`.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| UTL-03-001 | - | Settings: Rename Tool | S | 5 | `erp_utilities` | UTL-01-002, FRM-04-002 | 118 baris controller, 76 baris tes |
| UTL-03-002 | - | Settings: Video Settings | S | 5 | `erp_utilities` | UTL-01-002, FRM-04-002 | 56 baris controller, 38 baris tes |

## UTL-04 Logika inti (engine)

**Kriteria selesai:** Fungsi publik diport dengan unit test; untuk perhitungan uang/stok ada golden test yang dibandingkan dengan output Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| UTL-04-001 | - | Port `utilities/party_import_provider.py` | M | 5 | `erp_utilities` | UTL-01-002 | 307 baris Python |
| UTL-04-002 | - | Port `utilities/bulk_transaction.py` | M | 5 | `erp_utilities` | UTL-01-002 | 282 baris Python |
| UTL-04-003 | - | Port `utilities/product.py` | M | 5 | `erp_utilities` | UTL-01-002 | 156 baris Python |
| UTL-04-004 | - | Port `utilities/query.py` | S | 5 | `erp_utilities` | UTL-01-002 | 149 baris Python |
| UTL-04-005 | - | Port 5 file utilitas kecil | S | 5 | `erp_utilities` | UTL-01-002 | 147 baris Python |

## UTL-07 Laporan

**Kriteria selesai:** Filter, kolom, dan total sama dengan laporan Python pada data uji yang sama.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| UTL-07-001 | - | Laporan (Script Report): YouTube Interactions | S | 5 | `erp_utilities` | FRM-08-001, UTL-02-001 | 88 baris Python, 19 baris JS filter; DocType acuan: Video |

## UTL-08 Job terjadwal dan event

**Kriteria selesai:** Terdaftar di scheduler/event bus `frappe_core`; idempoten bila diulang; dicatat di log job.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| UTL-08-001 | - | Job hourly_maintenance: `erpnext.utilities.bulk_transaction.retry` | S | 5 | `erp_utilities` | FRM-07-002 | - |
| UTL-08-002 | - | Job hourly_maintenance: `erpnext.utilities.doctype.video.video.update_youtube_data` | S | 5 | `erp_utilities` | FRM-07-002 | - |

## UTL-09 Endpoint API

**Kriteria selesai:** Kontrak request/response terdokumentasi; permission dicek; tes API lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| UTL-09-001 | - | Endpoint API di `utilities/bulk_transaction.py` (2) | S | 5 | `erp_utilities` | FRM-06-002 | retry, transaction_processing |
| UTL-09-002 | - | Endpoint API di `utilities/doctype/rename_tool/rename_tool.py` (2) | S | 5 | `erp_utilities` | FRM-06-002 | get_doctypes, upload |
| UTL-09-003 | - | Endpoint API di `utilities/doctype/video/video.py` (2) | S | 5 | `erp_utilities` | FRM-06-002 | batch_update_youtube_data, get_id_from_url |
| UTL-09-004 | - | Endpoint API di `utilities/transaction_base.py` (1) | S | 5 | `erp_utilities` | FRM-06-002 | process_item_selection |

## UTL-10 UI (bergantung keputusan frontend)

**Kriteria selesai:** Form/list berfungsi setara dengan JS lama sesuai keputusan frontend.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| UTL-10-001 | - | UI form/list: Rename Tool | S | 5 | `erp_utilities` | FRM-01-003 | 80 baris JS |
| UTL-10-002 | - | UI form/list: Video | S | 5 | `erp_utilities` | FRM-01-003 | 49 baris JS |
| UTL-10-003 | - | UI form/list: Video Settings | S | 5 | `erp_utilities` | FRM-01-003 | 7 baris JS |

## UTL-11 Uji integrasi dan penerimaan modul

**Kriteria selesai:** Alur bisnis utama modul berjalan ujung ke ujung di Rust dan hasilnya cocok dengan ERPNext Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| UTL-11-001 | - | Uji alur ujung ke ujung modul Utilities (differential test vs ERPNext Python) | M | 5 | `erp_utilities` | UTL-02-001, FRM-11-001 | - |
