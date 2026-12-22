# 17. Communication

**Crate Rust:** `erp_communication`  
**Folder sumber:** `erpnext/communication/`  
**Kompleksitas rewrite:** Rendah

## Fungsi

Communication Medium: pengaturan kanal komunikasi dan jadwal slot penanganan.

## Ukuran

| Metrik | Nilai |
|---|---|
| DocType | 2 (1 child table) |
| DocType submittable | 0 |
| Laporan | 0 |
| Python (non-tes) | 69 baris |
| Python tes | 76 baris |
| JS/TS/Vue | 0 baris |
| Endpoint API (@frappe.whitelist) | 0 |

## Alur bisnis utama

- Dipakai Telephony untuk menentukan siapa menerima panggilan.

## DocType

Tipe: **T** transaksi (submittable: Draft -> Submitted -> Cancelled), **M** master, **S** settings/single, **P** pohon.

| DocType | Tipe | Field | Baris .py | Child table | Crate |
|---|---|---|---|---|---|
| Communication Medium | M | 8 | 42 | Communication Medium Timeslot | `erp_communication` |

## Laporan

Tidak ada.

## Ketergantungan

- **Import Python ke modul lain** (jumlah baris import): tidak ada
- **Field Link/Table ke DocType modul lain**: Setup (2), Buying (1)
- **Dependensi crate yang diusulkan**: erp_setup, frappe_core

## File inti yang harus dipelajari

- `erpnext/communication/doctype/communication_medium/`

Controller DocType terbesar: Communication Medium (42 baris), Communication Medium Timeslot (27 baris).

## Catatan untuk rewrite Rust

- Sangat kecil.
