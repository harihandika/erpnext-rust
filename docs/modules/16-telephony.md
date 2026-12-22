# 16. Telephony

**Crate Rust:** `erp_telephony`  
**Folder sumber:** `erpnext/telephony/`  
**Kompleksitas rewrite:** Rendah

## Fungsi

Telepon: Call Log, Incoming Call Settings, Voice Call Settings, Telephony Call Type.

## Ukuran

| Metrik | Nilai |
|---|---|
| DocType | 5 (1 child table) |
| DocType submittable | 1 |
| Laporan | 0 |
| Python (non-tes) | 528 baris |
| Python tes | 571 baris |
| JS/TS/Vue | 139 baris |
| Endpoint API (@frappe.whitelist) | 1 |

## Alur bisnis utama

- Integrasi telepon membuat Call Log yang ditautkan ke Lead/Contact.

## DocType

Tipe: **T** transaksi (submittable: Draft -> Submitted -> Cancelled), **M** master, **S** settings/single, **P** pohon.

| DocType | Tipe | Field | Baris .py | Child table | Crate |
|---|---|---|---|---|---|
| Telephony Call Type | T | 2 | 21 | - | `erp_telephony` |
| Call Log | M | 21 | 339 | - | `erp_telephony` |
| Incoming Call Settings | M | 7 | 84 | Incoming Call Handling Schedule | `erp_telephony` |
| Voice Call Settings | M | 6 | 57 | - | `erp_telephony` |

## Laporan

Tidak ada.

## Ketergantungan

- **Import Python ke modul lain** (jumlah baris import): crm (2)
- **Field Link/Table ke DocType modul lain**: frappe/core (3), Setup (2), Selling (1)
- **Dependensi crate yang diusulkan**: erp_crm, frappe_core

## File inti yang harus dipelajari

- `erpnext/telephony/doctype/call_log/call_log.py`

Controller DocType terbesar: Call Log (339 baris), Incoming Call Settings (84 baris), Voice Call Settings (57 baris), Incoming Call Handling Schedule (27 baris), Telephony Call Type (21 baris).

## Catatan untuk rewrite Rust

- Kecil; bergantung pada CRM. Prioritas rendah.
