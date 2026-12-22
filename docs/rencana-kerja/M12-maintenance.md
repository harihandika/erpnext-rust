# M12. Maintenance

Analisis modul: [../modules/12-maintenance.md](../modules/12-maintenance.md).  
Crate: `erp_maintenance` (fase 5).  
Butuh crate lain selesai lebih dulu: `frappe_core`, `erp_setup`, `erp_stock_core`.

**Jumlah tugas:** 9  
**Selesai:** 1 tugas, 1 dari 22 poin  
**Total poin relatif:** 22  
**Sebaran ukuran:** S 5, M 3, L 1

| Paket | Nama | Tugas | Poin |
|---|---|---|---|
| MNT-01 | Model dan skema | 1 | 1 |
| MNT-05 | Dokumen transaksi | 2 | 11 |
| MNT-06 | Pemetaan antar dokumen | 1 | 1 |
| MNT-07 | Laporan | 1 | 1 |
| MNT-09 | Endpoint API | 1 | 1 |
| MNT-10 | UI (bergantung keputusan frontend) | 2 | 4 |
| MNT-11 | Uji integrasi dan penerimaan modul | 1 | 3 |

## MNT-01 Model dan skema

**Kriteria selesai:** Struct Rust dibangkitkan dari JSON DocType (termasuk child table); tabel kompatibel dengan skema `tab<DocType>`; round-trip baca/tulis lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| MNT-01-001 | selesai | Model 5 DocType (3 child table) untuk `erp_maintenance` | S | 5 | `erp_maintenance` | FRM-02-002, FRM-03-002 | Struct dibangkitkan di crates/erp_maintenance/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |

## MNT-05 Dokumen transaksi

**Kriteria selesai:** Siklus Draft -> Submit -> Cancel -> Amend berjalan; posting GL/stok (bila ada) identik dengan Python pada data uji (differential test); status dokumen sumber ikut ter-update; tes Python diport dan lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| MNT-05-001 | - | Transaksi: Maintenance Schedule | L | 5 | `erp_maintenance` | MNT-01-001, FRM-04-002 | 673 baris controller, 511 baris tes; child: Maintenance Schedule Detail, Maintenance Schedule Item |
| MNT-05-002 | - | Transaksi: Maintenance Visit | M | 5 | `erp_maintenance` | MNT-01-001, FRM-04-002 | 414 baris controller, 393 baris tes; child: Maintenance Visit Purpose |

## MNT-06 Pemetaan antar dokumen

**Kriteria selesai:** Pemetaan berbasis metadata (dokumen generik), tanpa dependensi crate ke modul sumber; hasil sama dengan `get_mapped_doc` Python untuk data uji.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| MNT-06-001 | - | `make_maintenance_visit`: Maintenance Schedule -> Maintenance Visit | S | 5 | `erp_maintenance` | FRM-04-002, MNT-05-001, MNT-05-002 | Crate ditentukan oleh DocType tujuan |

## MNT-07 Laporan

**Kriteria selesai:** Filter, kolom, dan total sama dengan laporan Python pada data uji yang sama.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| MNT-07-001 | - | Laporan (Query Report): Maintenance Schedules | S | 5 | `erp_maintenance` | FRM-08-001, MNT-05-001 | 0 baris Python, 0 baris JS filter; DocType acuan: Maintenance Schedule |

## MNT-09 Endpoint API

**Kriteria selesai:** Kontrak request/response terdokumentasi; permission dicek; tes API lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| MNT-09-001 | - | Endpoint API di `maintenance/doctype/maintenance_schedule/maintenance_schedule.py` (5) | S | 5 | `erp_maintenance` | FRM-06-002 | generate_schedule, get_pending_data, get_serial_no_query, get_serial_nos_from_schedule, validate_end_date_visits |

## MNT-10 UI (bergantung keputusan frontend)

**Kriteria selesai:** Form/list berfungsi setara dengan JS lama sesuai keputusan frontend.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| MNT-10-001 | - | UI form/list: Maintenance Schedule | M | 5 | `erp_maintenance` | FRM-01-003 | 167 baris JS |
| MNT-10-002 | - | UI form/list: Maintenance Visit | S | 5 | `erp_maintenance` | FRM-01-003 | 131 baris JS |

## MNT-11 Uji integrasi dan penerimaan modul

**Kriteria selesai:** Alur bisnis utama modul berjalan ujung ke ujung di Rust dan hasilnya cocok dengan ERPNext Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| MNT-11-001 | - | Uji alur ujung ke ujung modul Maintenance (differential test vs ERPNext Python) | M | 5 | `erp_maintenance` | MNT-05-001, MNT-05-002, MNT-06-001, FRM-11-001 | - |
