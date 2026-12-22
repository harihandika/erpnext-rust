# M19. EDI

Analisis modul: [../modules/19-edi.md](../modules/19-edi.md).  
Crate: `erp_edi` (fase 5).  
Butuh crate lain selesai lebih dulu: `frappe_core`.

**Jumlah tugas:** 8  
**Selesai:** 1 tugas, 1 dari 18 poin  
**Total poin relatif:** 18  
**Sebaran ukuran:** S 3, M 5

| Paket | Nama | Tugas | Poin |
|---|---|---|---|
| EDI-01 | Model dan skema | 1 | 1 |
| EDI-02 | Master data | 2 | 6 |
| EDI-04 | Logika inti (engine) | 1 | 3 |
| EDI-09 | Endpoint API | 1 | 1 |
| EDI-10 | UI (bergantung keputusan frontend) | 2 | 4 |
| EDI-11 | Uji integrasi dan penerimaan modul | 1 | 3 |

## EDI-01 Model dan skema

**Kriteria selesai:** Struct Rust dibangkitkan dari JSON DocType (termasuk child table); tabel kompatibel dengan skema `tab<DocType>`; round-trip baca/tulis lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| EDI-01-001 | selesai | Model 2 DocType (0 child table) untuk `erp_edi` | S | 5 | `erp_edi` | FRM-02-002, FRM-03-002 | Struct dibangkitkan di crates/erp_edi/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |

## EDI-02 Master data

**Kriteria selesai:** Validasi, naming, default, dan permission sama dengan Python; hook controller diport; tes Python DocType ini diport dan lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| EDI-02-001 | - | Master: Code List | M | 5 | `erp_edi` | EDI-01-001, FRM-04-002 | 207 baris controller, 394 baris tes |
| EDI-02-002 | dikerjakan | Master: Common Code | M | 5 | `erp_edi` | EDI-01-001, FRM-04-002 | Validasi tautan unik: crates/erp_edi/src/common_code.rs, tests/common_code.rs (memory+PG). Belum: impor genericode. |

## EDI-04 Logika inti (engine)

**Kriteria selesai:** Fungsi publik diport dengan unit test; untuk perhitungan uang/stok ada golden test yang dibandingkan dengan output Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| EDI-04-001 | - | Port `edi/doctype/code_list/code_list_import.py` | M | 5 | `erp_edi` | EDI-01-001 | 230 baris Python |

## EDI-09 Endpoint API

**Kriteria selesai:** Kontrak request/response terdokumentasi; permission dicek; tes API lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| EDI-09-001 | - | Endpoint API di `edi/doctype/code_list/code_list_import.py` (2) | S | 5 | `erp_edi` | FRM-06-002 | import_genericode, process_genericode_import |

## EDI-10 UI (bergantung keputusan frontend)

**Kriteria selesai:** Form/list berfungsi setara dengan JS lama sesuai keputusan frontend.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| EDI-10-001 | - | UI form/list: Code List | M | 5 | `erp_edi` | FRM-01-003 | 270 baris JS |
| EDI-10-002 | - | UI form/list: Common Code | S | 5 | `erp_edi` | FRM-01-003 | 16 baris JS |

## EDI-11 Uji integrasi dan penerimaan modul

**Kriteria selesai:** Alur bisnis utama modul berjalan ujung ke ujung di Rust dan hasilnya cocok dengan ERPNext Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| EDI-11-001 | - | Uji alur ujung ke ujung modul EDI (differential test vs ERPNext Python) | M | 5 | `erp_edi` | EDI-02-001, EDI-02-002, FRM-11-001 | - |
