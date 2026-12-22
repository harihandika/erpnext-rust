# M17. Communication

Analisis modul: [../modules/17-communication.md](../modules/17-communication.md).  
Crate: `erp_communication` (fase 5).  
Butuh crate lain selesai lebih dulu: `frappe_core`, `erp_setup`.

**Jumlah tugas:** 3  
**Selesai:** 1 tugas, 1 dari 5 poin  
**Total poin relatif:** 5  
**Sebaran ukuran:** S 2, M 1

| Paket | Nama | Tugas | Poin |
|---|---|---|---|
| COM-01 | Model dan skema | 1 | 1 |
| COM-02 | Master data | 1 | 1 |
| COM-11 | Uji integrasi dan penerimaan modul | 1 | 3 |

## COM-01 Model dan skema

**Kriteria selesai:** Struct Rust dibangkitkan dari JSON DocType (termasuk child table); tabel kompatibel dengan skema `tab<DocType>`; round-trip baca/tulis lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| COM-01-001 | selesai | Model 2 DocType (1 child table) untuk `erp_communication` | S | 5 | `erp_communication` | FRM-02-002, FRM-03-002 | Struct dibangkitkan di crates/erp_communication/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |

## COM-02 Master data

**Kriteria selesai:** Validasi, naming, default, dan permission sama dengan Python; hook controller diport; tes Python DocType ini diport dan lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| COM-02-001 | - | Master: Communication Medium | S | 5 | `erp_communication` | COM-01-001, FRM-04-002 | 42 baris controller, 76 baris tes; child: Communication Medium Timeslot |

## COM-11 Uji integrasi dan penerimaan modul

**Kriteria selesai:** Alur bisnis utama modul berjalan ujung ke ujung di Rust dan hasilnya cocok dengan ERPNext Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| COM-11-001 | - | Uji alur ujung ke ujung modul Communication (differential test vs ERPNext Python) | M | 5 | `erp_communication` | COM-02-001, FRM-11-001 | - |
