# 01. Setup

**Crate Rust:** `erp_setup`  
**Folder sumber:** `erpnext/setup/`  
**Kompleksitas rewrite:** Sedang

## Fungsi

Fondasi semua modul: perusahaan (Company), karyawan dasar, struktur organisasi, dan master pengelompokan (Customer Group, Supplier Group, Item Group, Territory, Sales Person) yang berbentuk pohon. Juga UOM, Brand, Holiday List, kurs mata uang, aturan otorisasi, Email Digest, dan setup wizard.

## Ukuran

| Metrik | Nilai |
|---|---|
| DocType | 40 (12 child table) |
| DocType submittable | 1 |
| Laporan | 0 |
| Python (non-tes) | 9,987 baris |
| Python tes | 7,314 baris |
| JS/TS/Vue | 2,144 baris |
| Endpoint API (@frappe.whitelist) | 37 |

## Alur bisnis utama

- Setup wizard membuat Company, lalu Company membuat akun default, cost center, dan gudang default.
- Master pengelompokan (tree) dipakai sebagai default dan filter oleh Selling, Buying, Stock.
- Transaction Deletion Record menghapus semua transaksi satu Company (operasi besar dan berisiko).

## DocType

Tipe: **T** transaksi (submittable: Draft -> Submitted -> Cancelled), **M** master, **S** settings/single, **P** pohon.

| DocType | Tipe | Field | Baris .py | Child table | Crate |
|---|---|---|---|---|---|
| Transaction Deletion Record | T | 19 | 1333 | Transaction Deletion Record Details, Transaction Deletion Record Item, Transaction Deletion Record To Delete | `erp_setup` |
| Authorization Rule | M | 18 | 122 | - | `erp_setup` |
| Branch | M | 1 | 20 | - | `erp_setup` |
| Brand | M | 5 | 43 | Item Default | `erp_setup` |
| Company | M P | 145 | 1338 | - | `erp_setup` |
| Currency Exchange | M | 7 | 55 | - | `erp_setup` |
| Customer Group | M P | 13 | 112 | Customer Credit Limit, Party Account | `erp_setup` |
| Department | M P | 9 | 131 | - | `erp_setup` |
| Designation | M | 2 | 21 | - | `erp_setup` |
| Driver | M | 17 | 64 | Driving License Category | `erp_setup` |
| Email Digest | M | 43 | 1157 | Email Digest Recipient | `erp_setup` |
| Employee | M P | 109 | 926 | Employee Education, Employee External Work History, Employee Internal Work History | `erp_setup` |
| Employee Group | M | 3 | 28 | Employee Group Table | `erp_setup` |
| Holiday List | M | 19 | 239 | Holiday | `erp_setup` |
| Incoterm | M | 3 | 38 | - | `erp_setup` |
| Item Group | M P | 13 | 165 | Item Default, Item Tax | `erp_setup` |
| Party Type | M | 2 | 68 | - | `erp_setup` |
| Quotation Lost Reason | M | 1 | 20 | - | `erp_setup` |
| Sales Partner | M | 25 | 136 | Target Detail | `erp_setup` |
| Sales Person | M P | 14 | 193 | Target Detail | `erp_setup` |
| Supplier Group | M P | 10 | 85 | Party Account | `erp_setup` |
| Terms and Conditions | M | 10 | 262 | - | `erp_setup` |
| Territory | M P | 10 | 66 | Target Detail | `erp_setup` |
| UOM | M | 8 | 55 | - | `erp_setup` |
| UOM Conversion Factor | M | 5 | 47 | - | `erp_setup` |
| Vehicle | M | 28 | 46 | - | `erp_setup` |
| Authorization Control | S | 0 | 331 | - | `erp_setup` |
| Global Defaults | S | 14 | 129 | - | `erp_setup` |

Child table tanpa induk di modul mana pun (mungkin dipakai lewat kode atau sudah usang): Website Item Group.

## Laporan

Tidak ada.

## Ketergantungan

- **Import Python ke modul lain** (jumlah baris import): accounts (16), stock (11), utilities (3), selling (2), crm (2), manufacturing (1), controllers (1), regional (1), buying (1)
- **Field Link/Table ke DocType modul lain**: frappe/core (20), Accounts (11), Stock (7), Selling (2), Buying (1)
- **Dependensi crate yang diusulkan**: frappe_core

## File inti yang harus dipelajari

- `erpnext/setup/doctype/company/company.py`
- `erpnext/setup/setup_wizard/`
- `erpnext/setup/utils.py`
- `erpnext/setup/install.py`

Controller DocType terbesar: Company (1338 baris), Transaction Deletion Record (1333 baris), Email Digest (1157 baris), Employee (926 baris), Authorization Control (331 baris), Terms and Conditions (262 baris), Holiday List (239 baris), Sales Person (193 baris).

## Catatan untuk rewrite Rust

- Pohon (nested set: lft/rgt) dipakai 8 DocType di sini. Buat satu implementasi nested-set di frappe_core.
- Company punya efek samping besar saat insert (membuat akun dan gudang). Jadikan service eksplisit, bukan hook tersembunyi.
