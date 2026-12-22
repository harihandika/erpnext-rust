# 10. Subcontracting

**Crate Rust:** `erp_subcontracting`  
**Folder sumber:** `erpnext/subcontracting/`  
**Kompleksitas rewrite:** Tinggi

## Fungsi

Subkontrak (maklon): Subcontracting Order, Subcontracting Receipt, Subcontracting Inward Order, Subcontracting BOM.

## Ukuran

| Metrik | Nilai |
|---|---|
| DocType | 13 (9 child table) |
| DocType submittable | 3 |
| Laporan | 3 |
| Python (non-tes) | 4,796 baris |
| Python tes | 13,614 baris |
| JS/TS/Vue | 1,694 baris |
| Endpoint API (@frappe.whitelist) | 19 |

## Alur bisnis utama

- Purchase Order (subcontracted) -> Subcontracting Order -> Stock Entry (kirim bahan ke supplier) -> Subcontracting Receipt.
- Inward: menerima bahan dari pelanggan untuk diproses (Subcontracting Inward Order).

## DocType

Tipe: **T** transaksi (submittable: Draft -> Submitted -> Cancelled), **M** master, **S** settings/single, **P** pohon.

| DocType | Tipe | Field | Baris .py | Child table | Crate |
|---|---|---|---|---|---|
| Subcontracting Inward Order | T | 31 | 679 | Subcontracting Inward Order Item, Subcontracting Inward Order Received Item, Subcontracting Inward Order Secondary Item, Subcontracting Inward Order Service Item | `erp_subcontracting` |
| Subcontracting Order | T | 58 | 856 | Landed Cost Taxes and Charges, Subcontracting Order Item, Subcontracting Order Service Item, Subcontracting Order Supplied Item | `erp_subcontracting` |
| Subcontracting Receipt | T | 80 | 1628 | Landed Cost Taxes and Charges, Subcontracting Receipt Item, Subcontracting Receipt Supplied Item | `erp_subcontracting` |
| Subcontracting BOM | M | 13 | 243 | - | `erp_subcontracting` |

## Laporan

- **Script Report** (3): Subcontracted Items To Be Delivered, Subcontracted Raw Materials To Be Received, Subcontracting Inward Order Summary

## Ketergantungan

- **Import Python ke modul lain** (jumlah baris import): stock (16), accounts (8), controllers (7), manufacturing (5), buying (2), setup (2)
- **Field Link/Table ke DocType modul lain**: Stock (30), Setup (13), frappe/core (11), Accounts (8), Manufacturing (6), Projects (4), Buying (4), Selling (2)
- **Dependensi crate yang diusulkan**: erp_buying, erp_manufacturing, erp_setup, erp_stock, erp_stock_core, erp_transactions, frappe_core

## File inti yang harus dipelajari

- `erpnext/controllers/subcontracting_controller.py`
- `erpnext/controllers/subcontracting_inward_controller.py`
- `erpnext/subcontracting/doctype/subcontracting_receipt/subcontracting_receipt.py`

Controller DocType terbesar: Subcontracting Receipt (1628 baris), Subcontracting Order (856 baris), Subcontracting Inward Order (679 baris), Subcontracting BOM (243 baris), Subcontracting Receipt Item (72 baris), Subcontracting Order Item (53 baris), Subcontracting Inward Order Item (52 baris), Subcontracting Receipt Supplied Item (43 baris).

## Catatan untuk rewrite Rust

- Berada di lapisan paling atas: bergantung pada Buying, Stock, dan Manufacturing. Kerjakan paling akhir di antara modul transaksi.
- Rasio tes terhadap kode tinggi (13.614 baris tes). Manfaatkan sebagai spesifikasi.
