# M20. Portal

Analisis modul: [../modules/20-portal.md](../modules/20-portal.md).  
Crate: `erp_portal` (fase 5).  
Butuh crate lain selesai lebih dulu: `frappe_core`, `erp_stock_core`.

**Jumlah tugas:** 4  
**Selesai:** 1 tugas, 1 dari 6 poin  
**Total poin relatif:** 6  
**Sebaran ukuran:** S 3, M 1

| Paket | Nama | Tugas | Poin |
|---|---|---|---|
| PRT-01 | Model dan skema | 1 | 1 |
| PRT-04 | Logika inti (engine) | 1 | 1 |
| PRT-08 | Job terjadwal dan event | 1 | 1 |
| PRT-11 | Uji integrasi dan penerimaan modul | 1 | 3 |

## PRT-01 Model dan skema

**Kriteria selesai:** Struct Rust dibangkitkan dari JSON DocType (termasuk child table); tabel kompatibel dengan skema `tab<DocType>`; round-trip baca/tulis lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| PRT-01-001 | selesai | Model 2 DocType (2 child table) untuk `erp_portal` | S | 5 | `erp_portal` | FRM-02-002, FRM-03-002 | Struct dibangkitkan di crates/erp_portal/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |

## PRT-04 Logika inti (engine)

**Kriteria selesai:** Fungsi publik diport dengan unit test; untuk perhitungan uang/stok ada golden test yang dibandingkan dengan output Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| PRT-04-001 | - | Port `portal/utils.py` | S | 5 | `erp_portal` | PRT-01-001 | 88 baris Python |

## PRT-08 Job terjadwal dan event

**Kriteria selesai:** Terdaftar di scheduler/event bus `frappe_core`; idempoten bila diulang; dicatat di log job.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| PRT-08-001 | - | Event `User`.on_update -> `erpnext.portal.utils.set_default_role` | S | 5 | `erp_portal` | FRM-04-005 | - |

## PRT-11 Uji integrasi dan penerimaan modul

**Kriteria selesai:** Alur bisnis utama modul berjalan ujung ke ujung di Rust dan hasilnya cocok dengan ERPNext Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| PRT-11-001 | - | Uji alur ujung ke ujung modul Portal (differential test vs ERPNext Python) | M | 5 | `erp_portal` | FRM-11-001 | - |
