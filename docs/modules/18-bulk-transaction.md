# 18. Bulk Transaction

**Crate Rust:** `erp_bulk_transaction`  
**Folder sumber:** `erpnext/bulk_transaction/`  
**Kompleksitas rewrite:** Rendah

## Fungsi

Membuat dokumen secara massal dari list view (mis. banyak Sales Order -> Sales Invoice) dan mencatat hasilnya di log.

## Ukuran

| Metrik | Nilai |
|---|---|
| DocType | 2 (0 child table) |
| DocType submittable | 0 |
| Laporan | 0 |
| Python (non-tes) | 172 baris |
| Python tes | 252 baris |
| JS/TS/Vue | 43 baris |
| Endpoint API (@frappe.whitelist) | 0 |

## Alur bisnis utama

- List view -> job latar belakang -> Bulk Transaction Log Detail per dokumen.

## DocType

Tipe: **T** transaksi (submittable: Draft -> Submitted -> Cancelled), **M** master, **S** settings/single, **P** pohon.

| DocType | Tipe | Field | Baris .py | Child table | Crate |
|---|---|---|---|---|---|
| Bulk Transaction Log | M | 7 | 145 | - | `erp_bulk_transaction` |
| Bulk Transaction Log Detail | M | 8 | 27 | - | `erp_bulk_transaction` |

## Laporan

Tidak ada.

## Ketergantungan

- **Import Python ke modul lain** (jumlah baris import): tidak ada
- **Field Link/Table ke DocType modul lain**: frappe/core (1)
- **Dependensi crate yang diusulkan**: frappe_core

## File inti yang harus dipelajari

- `erpnext/utilities/bulk_transaction.py`
- `erpnext/bulk_transaction/doctype/bulk_transaction_log/`

Controller DocType terbesar: Bulk Transaction Log (145 baris), Bulk Transaction Log Detail (27 baris).

## Catatan untuk rewrite Rust

- Butuh antrian job latar belakang di frappe_core.
