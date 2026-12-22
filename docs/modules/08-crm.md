# 08. CRM

**Crate Rust:** `erp_crm`  
**Folder sumber:** `erpnext/crm/`  
**Kompleksitas rewrite:** Rendah-sedang

## Fungsi

Manajemen pelanggan prospek: Lead, Opportunity, Prospect, Campaign, Email Campaign, Contract, Appointment, Competitor.

## Ukuran

| Metrik | Nilai |
|---|---|
| DocType | 28 (13 child table) |
| DocType submittable | 2 |
| Laporan | 9 |
| Python (non-tes) | 5,838 baris |
| Python tes | 4,619 baris |
| JS/TS/Vue | 1,473 baris |
| Endpoint API (@frappe.whitelist) | 26 |

## Alur bisnis utama

- Lead -> Opportunity -> Quotation (Selling) -> Customer.
- Email Campaign mengirim email terjadwal; Appointment memakai jadwal slot.

## DocType

Tipe: **T** transaksi (submittable: Draft -> Submitted -> Cancelled), **M** master, **S** settings/single, **P** pohon.

| DocType | Tipe | Field | Baris .py | Child table | Crate |
|---|---|---|---|---|---|
| Contract | T | 32 | 334 | Contract Fulfilment Checklist | `erp_crm` |
| Appointment | M | 18 | 570 | - | `erp_crm` |
| Campaign | M | 7 | 74 | Campaign Email Schedule | `erp_crm` |
| Competitor | M | 2 | 21 | - | `erp_crm` |
| Contract Template | M | 7 | 63 | Contract Template Fulfilment Terms | `erp_crm` |
| Email Campaign | M | 8 | 302 | - | `erp_crm` |
| Lead | M | 71 | 430 | CRM Note | `erp_crm` |
| Market Segment | M | 1 | 20 | - | `erp_crm` |
| Opportunity | M | 84 | 616 | CRM Note, Competitor Detail, Opportunity Item, Opportunity Lost Reason Detail | `erp_crm` |
| Opportunity Lost Reason | M | 1 | 20 | - | `erp_crm` |
| Opportunity Type | M | 1 | 20 | - | `erp_crm` |
| Prospect | M | 31 | 230 | CRM Note, Prospect Lead, Prospect Opportunity | `erp_crm` |
| Sales Stage | M | 1 | 20 | - | `erp_crm` |
| Appointment Booking Settings | S | 20 | 133 | Appointment Booking Slots | `erp_crm` |
| CRM Settings | S | 19 | 103 | Frappe CRM Allowed User | `erp_crm` |

Child table tanpa induk di modul mana pun (mungkin dipakai lewat kode atau sudah usang): Availability Of Slots, Lost Reason Detail.

## Laporan

- **Script Report** (9): Campaign Efficiency, First Response Time for Opportunity, Lead Conversion Time, Lead Details, Lead Owner Efficiency, Lost Opportunity, Opportunity Summary by Sales Stage, Prospects Engaged But Not Converted, Sales Pipeline Analytics

## Ketergantungan

- **Import Python ke modul lain** (jumlah baris import): accounts (13), setup (5), telephony (1), controllers (1), selling (1), exceptions (1), stock (1), utilities (1)
- **Field Link/Table ke DocType modul lain**: frappe/core (29), Setup (12), Selling (4), Stock (1)
- **Dependensi crate yang diusulkan**: erp_setup, frappe_core

## File inti yang harus dipelajari

- `erpnext/crm/doctype/lead/lead.py`
- `erpnext/crm/doctype/opportunity/opportunity.py`
- `erpnext/crm/utils.py`

Controller DocType terbesar: Opportunity (616 baris), Appointment (570 baris), Lead (430 baris), Contract (334 baris), Email Campaign (302 baris), Prospect (230 baris), Appointment Booking Settings (133 baris), CRM Settings (103 baris).

## Catatan untuk rewrite Rust

- Banyak bergantung pada Contact/Address dan Email dari Frappe. Butuh modul email dan kontak di frappe_core.
- Logika relatif sederhana; cocok setelah Setup.
