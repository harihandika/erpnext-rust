# 05. Buying

**Crate Rust:** `erp_buying`  
**Folder sumber:** `erpnext/buying/`  
**Kompleksitas rewrite:** Sedang-tinggi

## Fungsi

Pembelian: Supplier, Request for Quotation, Supplier Quotation, Purchase Order, Supplier Scorecard, Buying Settings.

## Ukuran

| Metrik | Nilai |
|---|---|
| DocType | 19 (9 child table) |
| DocType submittable | 4 |
| Laporan | 10 |
| Python (non-tes) | 7,929 baris |
| Python tes | 7,960 baris |
| JS/TS/Vue | 3,024 baris |
| Endpoint API (@frappe.whitelist) | 30 |

## Alur bisnis utama

- Material Request (Stock) -> RFQ -> Supplier Quotation -> Purchase Order -> Purchase Receipt (Stock) -> Purchase Invoice (Accounts).
- Purchase Order bisa berupa subcontracting dan memicu Subcontracting Order.
- Supplier Scorecard dihitung berkala lewat variabel berbasis query.

## DocType

Tipe: **T** transaksi (submittable: Draft -> Submitted -> Cancelled), **M** master, **S** settings/single, **P** pohon.

| DocType | Tipe | Field | Baris .py | Child table | Crate |
|---|---|---|---|---|---|
| Purchase Order | T | 155 | 705 | Item Wise Tax Detail, Payment Schedule, Pricing Rule Detail, Purchase Order Item, Purchase Taxes and Charges | `erp_buying` |
| Request for Quotation | T | 42 | 561 | Request for Quotation Item, Request for Quotation Supplier | `erp_buying` |
| Supplier Quotation | T | 111 | 287 | Item Wise Tax Detail, Pricing Rule Detail, Purchase Taxes and Charges, Supplier Quotation Item | `erp_buying` |
| Supplier Scorecard Period | T | 12 | 215 | Supplier Scorecard Scoring Criteria, Supplier Scorecard Scoring Variable | `erp_buying` |
| Supplier | M | 82 | 332 | Allowed To Transact With, Company Restriction, Customer Number At Supplier, Party Account, Portal User | `erp_party` |
| Supplier Scorecard | M | 21 | 452 | Supplier Scorecard Scoring Criteria, Supplier Scorecard Scoring Standing | `erp_buying` |
| Supplier Scorecard Criteria | M | 4 | 84 | - | `erp_buying` |
| Supplier Scorecard Standing | M | 12 | 47 | - | `erp_buying` |
| Supplier Scorecard Variable | M | 6 | 546 | - | `erp_buying` |
| Buying Settings | S | 48 | 138 | - | `erp_buying` |

## Laporan

- **Script Report** (10): Item-wise Purchase History, Procurement Tracker, Purchase Analytics, Purchase Order Analysis, Purchase Order Trends, Requested Items to Order and Receive, Subcontract Order Summary, Subcontracted Item To Be Received, Subcontracted Raw Materials To Be Transferred, Supplier Quotation Comparison

## Ketergantungan

- **Import Python ke modul lain** (jumlah baris import): accounts (29), stock (15), controllers (15), utilities (6), selling (4), setup (3), subcontracting (3), manufacturing (2), deprecation_dumpster (1)
- **Field Link/Table ke DocType modul lain**: Accounts (29), Setup (27), frappe/core (25), Stock (19), Selling (5), Manufacturing (5), Projects (5), CRM (2), Assets (1), Utilities (1)
- **Dependensi crate yang diusulkan**: erp_accounts_core, erp_party, erp_setup, erp_stock_core, erp_transactions, frappe_core

## File inti yang harus dipelajari

- `erpnext/buying/doctype/purchase_order/purchase_order.py`
- `erpnext/controllers/buying_controller.py`
- `erpnext/buying/doctype/supplier_scorecard/supplier_scorecard.py`
- `erpnext/buying/utils.py`

Controller DocType terbesar: Purchase Order (705 baris), Request for Quotation (561 baris), Supplier Scorecard Variable (546 baris), Supplier Scorecard (452 baris), Supplier (332 baris), Supplier Quotation (287 baris), Supplier Scorecard Period (215 baris), Buying Settings (138 baris).

## Catatan untuk rewrite Rust

- BuyingController (1.901 baris) berbagi banyak logika dengan SellingController lewat AccountsController. Satukan di erp_transactions.
- Supplier Scorecard Variable menjalankan query dinamis. Di Rust ini perlu daftar fungsi terdaftar, bukan SQL bebas.
- Supplier dipindah ke crate erp_party karena Accounts dan Stock juga memakai logikanya.
