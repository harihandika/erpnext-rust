# 11. Support

**Crate Rust:** `erp_support`  
**Folder sumber:** `erpnext/support/`  
**Kompleksitas rewrite:** Rendah-sedang

## Fungsi

Layanan pelanggan: Issue, Service Level Agreement, Warranty Claim, Issue Priority/Type.

## Ukuran

| Metrik | Nilai |
|---|---|
| DocType | 11 (5 child table) |
| DocType submittable | 0 |
| Laporan | 4 |
| Python (non-tes) | 3,006 baris |
| Python tes | 3,148 baris |
| JS/TS/Vue | 727 baris |
| Endpoint API (@frappe.whitelist) | 10 |

## Alur bisnis utama

- Issue dibuat dari email/portal; SLA menghitung tenggat respons dan resolusi berdasarkan jam kerja dan hari libur.

## DocType

Tipe: **T** transaksi (submittable: Draft -> Submitted -> Cancelled), **M** master, **S** settings/single, **P** pohon.

| DocType | Tipe | Field | Baris .py | Child table | Crate |
|---|---|---|---|---|---|
| Issue | M | 46 | 574 | - | `erp_support` |
| Issue Priority | M | 1 | 20 | - | `erp_support` |
| Issue Type | M | 1 | 20 | - | `erp_support` |
| Service Level Agreement | M | 25 | 1234 | Pause SLA On Status, SLA Fulfilled On Status, Service Day, Service Level Priority | `erp_support` |
| Warranty Claim | M | 38 | 183 | - | `erp_support` |
| Support Settings | S | 23 | 36 | Support Search Source | `erp_support` |

## Laporan

- **Script Report** (4): First Response Time for Issues, Issue Analytics, Issue Summary, Support Hour Distribution

## Ketergantungan

- **Import Python ke modul lain** (jumlah baris import): accounts (5), controllers (2), utilities (1)
- **Field Link/Table ke DocType modul lain**: frappe/core (7), Setup (5), Selling (2), Stock (2), CRM (1), Projects (1)
- **Dependensi crate yang diusulkan**: erp_setup, frappe_core

## File inti yang harus dipelajari

- `erpnext/support/doctype/service_level_agreement/service_level_agreement.py`
- `erpnext/support/doctype/issue/issue.py`

Controller DocType terbesar: Service Level Agreement (1234 baris), Issue (574 baris), Warranty Claim (183 baris), Support Search Source (36 baris), Support Settings (36 baris), Service Level Priority (27 baris), Service Day (26 baris), Pause SLA On Status (24 baris).

## Catatan untuk rewrite Rust

- Ketergantungan sangat rendah. Kandidat pilot yang baik, tapi logika SLA (perhitungan jam kerja) cukup teliti.
- Bergantung pada Communication/Email dari Frappe.
