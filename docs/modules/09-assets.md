# 09. Assets

**Crate Rust:** `erp_assets`  
**Folder sumber:** `erpnext/assets/`  
**Kompleksitas rewrite:** Sedang-tinggi

## Fungsi

Aset tetap: Asset, Asset Category, jadwal penyusutan, perpindahan, perbaikan, kapitalisasi, penyesuaian nilai, pemeliharaan aset, Location (pohon).

## Ukuran

| Metrik | Nilai |
|---|---|
| DocType | 26 (12 child table) |
| DocType submittable | 8 |
| Laporan | 3 |
| Python (non-tes) | 8,931 baris |
| Python tes | 9,242 baris |
| JS/TS/Vue | 2,630 baris |
| Endpoint API (@frappe.whitelist) | 40 |

## Alur bisnis utama

- Purchase Receipt/Invoice -> Asset; Asset Depreciation Schedule membuat Journal Entry penyusutan secara terjadwal.
- Asset Capitalization menggabungkan item stok/aset menjadi aset baru (menyentuh Stock dan Accounts).

## DocType

Tipe: **T** transaksi (submittable: Draft -> Submitted -> Cancelled), **M** master, **S** settings/single, **P** pohon.

| DocType | Tipe | Field | Baris .py | Child table | Crate |
|---|---|---|---|---|---|
| Asset | T | 77 | 1538 | Asset Finance Book | `erp_assets` |
| Asset Capitalization | T | 39 | 917 | Asset Capitalization Asset Item, Asset Capitalization Service Item, Asset Capitalization Stock Item | `erp_assets` |
| Asset Depreciation Schedule | T | 25 | 410 | Depreciation Schedule | `erp_assets` |
| Asset Maintenance Log | T | 23 | 168 | - | `erp_assets` |
| Asset Movement | T | 11 | 249 | Asset Movement Item | `erp_assets` |
| Asset Repair | T | 38 | 653 | Asset Repair Consumed Item, Asset Repair Purchase Invoice | `erp_assets` |
| Asset Shift Allocation | T | 10 | 303 | Depreciation Schedule | `erp_assets` |
| Asset Value Adjustment | T | 17 | 323 | - | `erp_assets` |
| Asset Activity | M | 7 | 54 | - | `erp_assets` |
| Asset Category | M | 9 | 306 | Asset Category Account, Asset Finance Book | `erp_assets` |
| Asset Maintenance | M | 13 | 292 | Asset Maintenance Task | `erp_assets` |
| Asset Maintenance Team | M | 7 | 96 | Maintenance Team Member | `erp_assets` |
| Asset Shift Factor | M | 3 | 43 | - | `erp_assets` |
| Location | M P | 17 | 250 | - | `erp_assets` |

Child table tanpa induk di modul mana pun (mungkin dipakai lewat kode atau sudah usang): Linked Location.

## Laporan

- **Report Builder** (2): Asset Activity, Asset Maintenance
- **Script Report** (1): Fixed Asset Register

## Ketergantungan

- **Import Python ke modul lain** (jumlah baris import): accounts (20), stock (9), controllers (4), setup (2)
- **Field Link/Table ke DocType modul lain**: Accounts (25), Setup (16), Stock (12), frappe/core (6), Projects (3), Selling (1), Buying (1)
- **Dependensi crate yang diusulkan**: erp_accounts_core, erp_setup, erp_stock_core, erp_transactions, frappe_core

## File inti yang harus dipelajari

- `erpnext/assets/doctype/asset/asset.py`
- `erpnext/assets/doctype/asset/depreciation.py`
- `erpnext/assets/doctype/asset_depreciation_schedule/`
- `erpnext/assets/doctype/asset_capitalization/asset_capitalization.py`

Controller DocType terbesar: Asset (1538 baris), Asset Capitalization (917 baris), Asset Repair (653 baris), Asset Depreciation Schedule (410 baris), Asset Value Adjustment (323 baris), Asset Category (306 baris), Asset Shift Allocation (303 baris), Asset Maintenance (292 baris).

## Catatan untuk rewrite Rust

- Rumus penyusutan (Straight Line, Written Down Value, Double Declining, Manual, shift-based) harus diuji per tanggal dan pembulatan.
- Job penyusutan terjadwal butuh scheduler di frappe_core.
