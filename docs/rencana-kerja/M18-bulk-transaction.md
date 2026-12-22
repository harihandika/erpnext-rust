# M18. Bulk Transaction

Analisis modul: [../modules/18-bulk-transaction.md](../modules/18-bulk-transaction.md).  
Crate: `erp_bulk_transaction` (fase 5).  
Butuh crate lain selesai lebih dulu: `frappe_core`.

**Jumlah tugas:** 6  
**Selesai:** 2 tugas, 2 dari 10 poin  
**Total poin relatif:** 10  
**Sebaran ukuran:** S 4, M 2

| Paket | Nama | Tugas | Poin |
|---|---|---|---|
| BLK-01 | Model dan skema | 1 | 1 |
| BLK-02 | Master data | 2 | 4 |
| BLK-10 | UI (bergantung keputusan frontend) | 2 | 2 |
| BLK-11 | Uji integrasi dan penerimaan modul | 1 | 3 |

## BLK-01 Model dan skema

**Kriteria selesai:** Struct Rust dibangkitkan dari JSON DocType (termasuk child table); tabel kompatibel dengan skema `tab<DocType>`; round-trip baca/tulis lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| BLK-01-001 | selesai | Model 2 DocType (0 child table) untuk `erp_bulk_transaction` | S | 5 | `erp_bulk_transaction` | FRM-02-002, FRM-03-002 | Struct dibangkitkan di crates/erp_bulk_transaction/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |

## BLK-02 Master data

**Kriteria selesai:** Validasi, naming, default, dan permission sama dengan Python; hook controller diport; tes Python DocType ini diport dan lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| BLK-02-001 | - | Master: Bulk Transaction Log | M | 5 | `erp_bulk_transaction` | BLK-01-001, FRM-04-002 | 145 baris controller, 153 baris tes |
| BLK-02-002 | selesai | Master: Bulk Transaction Log Detail | S | 5 | `erp_bulk_transaction` | BLK-01-001, FRM-04-002 | Tanpa logika di Python; penamaan, field wajib, baca, hapus diuji: crates/erp_bulk_transaction/tests/plain.rs (memory+PG). |

## BLK-10 UI (bergantung keputusan frontend)

**Kriteria selesai:** Form/list berfungsi setara dengan JS lama sesuai keputusan frontend.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| BLK-10-001 | - | UI form/list: Bulk Transaction Log | S | 5 | `erp_bulk_transaction` | FRM-01-003 | 35 baris JS |
| BLK-10-002 | - | UI form/list: Bulk Transaction Log Detail | S | 5 | `erp_bulk_transaction` | FRM-01-003 | 8 baris JS |

## BLK-11 Uji integrasi dan penerimaan modul

**Kriteria selesai:** Alur bisnis utama modul berjalan ujung ke ujung di Rust dan hasilnya cocok dengan ERPNext Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| BLK-11-001 | - | Uji alur ujung ke ujung modul Bulk Transaction (differential test vs ERPNext Python) | M | 5 | `erp_bulk_transaction` | BLK-02-001, BLK-02-002, FRM-11-001 | - |
