# 14. Regional

**Crate Rust:** `erp_regional`  
**Folder sumber:** `erpnext/regional/`  
**Kompleksitas rewrite:** Rendah-sedang

## Fungsi

Aturan khusus negara: UAE VAT, South Africa VAT, impor faktur supplier (Italia), Lower Deduction Certificate (India), dan regional_overrides.

## Ukuran

| Metrik | Nilai |
|---|---|
| DocType | 5 (1 child table) |
| DocType submittable | 0 |
| Laporan | 4 |
| Python (non-tes) | 3,648 baris |
| Python tes | 1,831 baris |
| JS/TS/Vue | 263 baris |
| Endpoint API (@frappe.whitelist) | 3 |

## Alur bisnis utama

- Hook regional_overrides mengganti fungsi tertentu berdasarkan negara Company.

## DocType

Tipe: **T** transaksi (submittable: Draft -> Submitted -> Cancelled), **M** master, **S** settings/single, **P** pohon.

| DocType | Tipe | Field | Baris .py | Child table | Crate |
|---|---|---|---|---|---|
| Import Supplier Invoice | M | 11 | 488 | - | `erp_regional` |
| Lower Deduction Certificate | M | 18 | 134 | - | `erp_regional` |
| South Africa VAT Settings | M | 2 | 66 | South Africa VAT Account | `erp_regional` |
| UAE VAT Settings | M | 2 | 54 | UAE VAT Account | `erp_regional` |

## Laporan

- **Script Report** (4): Electronic Invoice Register, IRS 1099, UAE VAT 201, VAT Audit Report

## Ketergantungan

- **Import Python ke modul lain** (jumlah baris import): accounts (10), controllers (2), stock (1)
- **Field Link/Table ke DocType modul lain**: Accounts (5), Setup (5), Stock (2), Buying (1)
- **Dependensi crate yang diusulkan**: erp_accounts, erp_accounts_core, erp_transactions, frappe_core

## File inti yang harus dipelajari

- `erpnext/regional/`
- `erpnext/hooks.py (regional_overrides)`

Controller DocType terbesar: Import Supplier Invoice (488 baris), Lower Deduction Certificate (134 baris), South Africa VAT Settings (66 baris), UAE VAT Settings (54 baris), UAE VAT Account (24 baris).

## Catatan untuk rewrite Rust

- Di Rust, gunakan trait per negara yang dipilih saat runtime berdasarkan Company.country.
- Untuk Indonesia (PPN, e-Faktur, PPh) tidak ada di sini; perlu dibuat sendiri bila dibutuhkan.
