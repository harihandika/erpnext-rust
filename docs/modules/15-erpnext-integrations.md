# 15. ERPNext Integrations

**Crate Rust:** `erp_integrations`  
**Folder sumber:** `erpnext/erpnext_integrations/`  
**Kompleksitas rewrite:** Rendah

## Fungsi

Integrasi pihak ketiga: Plaid (sinkronisasi transaksi bank).

## Ukuran

| Metrik | Nilai |
|---|---|
| DocType | 1 (0 child table) |
| DocType submittable | 0 |
| Laporan | 0 |
| Python (non-tes) | 530 baris |
| Python tes | 241 baris |
| JS/TS/Vue | 170 baris |
| Endpoint API (@frappe.whitelist) | 7 |

## Alur bisnis utama

- Plaid Settings -> menarik transaksi bank -> Bank Transaction (Accounts).

## DocType

Tipe: **T** transaksi (submittable: Draft -> Submitted -> Cancelled), **M** master, **S** settings/single, **P** pohon.

| DocType | Tipe | Field | Baris .py | Child table | Crate |
|---|---|---|---|---|---|
| Plaid Settings | S | 9 | 415 | - | `erp_integrations` |

## Laporan

Tidak ada.

## Ketergantungan

- **Import Python ke modul lain** (jumlah baris import): tidak ada
- **Field Link/Table ke DocType modul lain**: tidak ada
- **Dependensi crate yang diusulkan**: erp_accounts, frappe_core

## File inti yang harus dipelajari

- `erpnext/erpnext_integrations/doctype/plaid_settings/`

Controller DocType terbesar: Plaid Settings (415 baris).

## Catatan untuk rewrite Rust

- Opsional. Plaid umumnya tidak dipakai di Indonesia; prioritas rendah.
