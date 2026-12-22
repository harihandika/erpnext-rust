# 21. Utilities

**Crate Rust:** `erp_utilities`  
**Folder sumber:** `erpnext/utilities/`  
**Kompleksitas rewrite:** Rendah

## Fungsi

Utilitas umum: Video, Rename Tool, Portal User, serta fungsi pembantu yang dipakai modul lain.

## Ukuran

| Metrik | Nilai |
|---|---|
| DocType | 4 (1 child table) |
| DocType submittable | 0 |
| Laporan | 1 |
| Python (non-tes) | 2,417 baris |
| Python tes | 1,141 baris |
| JS/TS/Vue | 158 baris |
| Endpoint API (@frappe.whitelist) | 7 |

## Alur bisnis utama

- Rename Tool mengganti nama dokumen secara massal (memperbarui semua link).

## DocType

Tipe: **T** transaksi (submittable: Draft -> Submitted -> Cancelled), **M** master, **S** settings/single, **P** pohon.

| DocType | Tipe | Field | Baris .py | Child table | Crate |
|---|---|---|---|---|---|
| Video | M | 16 | 206 | - | `erp_utilities` |
| Rename Tool | S | 3 | 118 | - | `erp_utilities` |
| Video Settings | S | 4 | 56 | - | `erp_utilities` |

## Laporan

- **Script Report** (1): YouTube Interactions

## Ketergantungan

- **Import Python ke modul lain** (jumlah baris import): accounts (8), stock (4), selling (3), buying (2), controllers (1), manufacturing (1), setup (1)
- **Field Link/Table ke DocType modul lain**: frappe/core (2)
- **Dependensi crate yang diusulkan**: frappe_core

## File inti yang harus dipelajari

- `erpnext/utilities/`

Controller DocType terbesar: Video (206 baris), Rename Tool (118 baris), Video Settings (56 baris), Portal User (23 baris).

## Catatan untuk rewrite Rust

- Rename dokumen harus memperbarui semua field Link yang merujuk. Ini fitur frappe_core, bukan modul ERP.
