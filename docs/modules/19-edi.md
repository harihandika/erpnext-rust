# 19. EDI

**Crate Rust:** `erp_edi`  
**Folder sumber:** `erpnext/edi/`  
**Kompleksitas rewrite:** Rendah

## Fungsi

Daftar kode standar (Code List, Common Code), mis. kode UN/ECE untuk pertukaran data elektronik.

## Ukuran

| Metrik | Nilai |
|---|---|
| DocType | 2 (0 child table) |
| DocType submittable | 0 |
| Laporan | 0 |
| Python (non-tes) | 586 baris |
| Python tes | 403 baris |
| JS/TS/Vue | 286 baris |
| Endpoint API (@frappe.whitelist) | 2 |

## Alur bisnis utama

- Code List diimpor dari file standar; Common Code dipetakan ke record ERPNext.

## DocType

Tipe: **T** transaksi (submittable: Draft -> Submitted -> Cancelled), **M** master, **S** settings/single, **P** pohon.

| DocType | Tipe | Field | Baris .py | Child table | Crate |
|---|---|---|---|---|---|
| Code List | M | 10 | 207 | - | `erp_edi` |
| Common Code | M | 9 | 149 | - | `erp_edi` |

## Laporan

Tidak ada.

## Ketergantungan

- **Import Python ke modul lain** (jumlah baris import): tidak ada
- **Field Link/Table ke DocType modul lain**: frappe/core (1)
- **Dependensi crate yang diusulkan**: frappe_core

## File inti yang harus dipelajari

- `erpnext/edi/doctype/code_list/`
- `erpnext/edi/doctype/common_code/`

Controller DocType terbesar: Code List (207 baris), Common Code (149 baris).

## Catatan untuk rewrite Rust

- Kecil dan terisolasi.
