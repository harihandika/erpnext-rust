# 20. Portal

**Crate Rust:** `erp_portal`  
**Folder sumber:** `erpnext/portal/`  
**Kompleksitas rewrite:** Rendah

## Fungsi

Pengaturan portal web (Website Attribute, Website Filter Field) untuk tampilan item/pesanan di portal pelanggan.

## Ukuran

| Metrik | Nilai |
|---|---|
| DocType | 2 (2 child table) |
| DocType submittable | 0 |
| Laporan | 0 |
| Python (non-tes) | 134 baris |
| Python tes | 29 baris |
| JS/TS/Vue | 0 baris |
| Endpoint API (@frappe.whitelist) | 0 |

## Alur bisnis utama

- Dipakai halaman portal di erpnext/www dan templates.

## DocType

Tipe: **T** transaksi (submittable: Draft -> Submitted -> Cancelled), **M** master, **S** settings/single, **P** pohon.

| DocType | Tipe | Field | Baris .py | Child table | Crate |
|---|---|---|---|---|---|

Child table tanpa induk di modul mana pun (mungkin dipakai lewat kode atau sudah usang): Website Attribute, Website Filter Field.

## Laporan

Tidak ada.

## Ketergantungan

- **Import Python ke modul lain** (jumlah baris import): tidak ada
- **Field Link/Table ke DocType modul lain**: Stock (1)
- **Dependensi crate yang diusulkan**: erp_stock_core, frappe_core

## File inti yang harus dipelajari

- `erpnext/portal/`
- `erpnext/www/`
- `erpnext/templates/`

Controller DocType terbesar: Website Attribute (23 baris), Website Filter Field (23 baris).

## Catatan untuk rewrite Rust

- Bagian UI web; tergantung keputusan frontend (lihat 00-frappe-framework.md).
