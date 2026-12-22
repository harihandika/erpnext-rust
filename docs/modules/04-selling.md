# 04. Selling

**Crate Rust:** `erp_selling`  
**Folder sumber:** `erpnext/selling/`  
**Kompleksitas rewrite:** Tinggi

## Fungsi

Penjualan: Customer, Quotation, Sales Order, Product Bundle, Proforma Invoice, Installation Note, Selling Settings, dan laporan penjualan.

## Ukuran

| Metrik | Nilai |
|---|---|
| DocType | 20 (8 child table) |
| DocType submittable | 5 |
| Laporan | 23 |
| Python (non-tes) | 13,765 baris |
| Python tes | 15,357 baris |
| JS/TS/Vue | 9,324 baris |
| Endpoint API (@frappe.whitelist) | 69 |

## Alur bisnis utama

- Lead/Opportunity (CRM) -> Quotation -> Sales Order -> Delivery Note (Stock) / Sales Invoice (Accounts).
- Fungsi make_*() di sales_order.py memetakan dokumen ke dokumen berikutnya (get_mapped_doc).
- Status Sales Order (per_delivered, per_billed) di-update balik oleh Delivery Note dan Sales Invoice lewat status_updater.

## DocType

Tipe: **T** transaksi (submittable: Draft -> Submitted -> Cancelled), **M** master, **S** settings/single, **P** pohon.

| DocType | Tipe | Field | Baris .py | Child table | Crate |
|---|---|---|---|---|---|
| Installation Note | T | 23 | 213 | Installation Note Item | `erp_selling` |
| Product Bundle | T | 11 | 304 | Product Bundle Item | `erp_selling` |
| Proforma Invoice | T | 29 | 354 | Proforma Invoice Item | `erp_selling` |
| Quotation | T | 135 | 671 | Competitor Detail, Item Wise Tax Detail, Packed Item, Payment Schedule, Pricing Rule Detail, Quotation Item, Quotation Lost Reason Detail, Sales Taxes and Charges | `erp_selling` |
| Sales Order | T | 176 | 1196 | Item Wise Tax Detail, Packed Item, Payment Schedule, Pricing Rule Detail, Sales Order Item, Sales Taxes and Charges, Sales Team | `erp_selling` |
| Customer | M | 101 | 1077 | Allowed To Transact With, Company Restriction, Customer Credit Limit, Party Account, Portal User, Sales Team, Supplier Number At Customer | `erp_party` |
| Delivery Schedule Item | M | 13 | 29 | - | `erp_selling` |
| Industry Type | M | 1 | 20 | - | `erp_selling` |
| Party Specific Item | M | 5 | 319 | - | `erp_selling` |
| Sales Partner Type | M | 1 | 20 | - | `erp_selling` |
| SMS Center | S | 13 | 185 | - | `erp_selling` |
| Selling Settings | S | 63 | 248 | - | `erp_selling` |

## Laporan

- **Script Report** (23): Address And Contacts, Available Stock for Packing Items, Customer Acquisition and Loyalty, Customer Credit Balance, Customer-wise Item Price, Customers Without Any Sales Transactions, Inactive Customers, Item-wise Sales History, Lost Quotations, Payment Terms Status for Sales Order, Pending SO Items For Purchase Request, Quotation Trends, Sales Analytics, Sales Order Analysis, Sales Order Trends, Sales Partner Commission Summary, Sales Partner Target Variance based on Item Group, Sales Partner Transaction Summary, Sales Person Commission Summary, Sales Person Target Variance Based On Item Group, Sales Person-wise Transaction Summary, Territory Target Variance Based On Item Group, Territory-wise Sales

## Ketergantungan

- **Import Python ke modul lain** (jumlah baris import): accounts (43), stock (37), controllers (16), utilities (8), crm (6), manufacturing (5), setup (3), subcontracting (2), buying (1)
- **Field Link/Table ke DocType modul lain**: Setup (38), frappe/core (36), Accounts (30), Stock (20), CRM (6), Buying (5), Projects (3), Manufacturing (3), Utilities (1)
- **Dependensi crate yang diusulkan**: erp_accounts_core, erp_crm, erp_party, erp_setup, erp_stock_core, erp_transactions, frappe_core

## File inti yang harus dipelajari

- `erpnext/selling/doctype/sales_order/sales_order.py`
- `erpnext/selling/doctype/customer/customer.py`
- `erpnext/controllers/selling_controller.py`
- `erpnext/controllers/taxes_and_totals.py`

Controller DocType terbesar: Sales Order (1196 baris), Customer (1077 baris), Quotation (671 baris), Proforma Invoice (354 baris), Party Specific Item (319 baris), Product Bundle (304 baris), Selling Settings (248 baris), Installation Note (213 baris).

## Catatan untuk rewrite Rust

- Update status balik lintas modul membuat siklus dependensi. Di Rust, jadikan berbasis data (nama DocType + field target) atau event bus, bukan panggilan langsung antar crate.
- Letakkan fungsi pemetaan 'make_X' di crate tujuan (mis. make_delivery_note di erp_stock) agar arah dependensi tetap satu arah.
- Customer dipindah ke crate erp_party karena Accounts dan Stock juga memakai logikanya.
