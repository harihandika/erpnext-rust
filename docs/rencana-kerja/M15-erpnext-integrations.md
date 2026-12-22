# M15. ERPNext Integrations

Analisis modul: [../modules/15-erpnext-integrations.md](../modules/15-erpnext-integrations.md).  
Crate: `erp_integrations` (fase 5).  
Butuh crate lain selesai lebih dulu: `frappe_core`, `erp_accounts`.

**Jumlah tugas:** 8  
**Selesai:** 1 tugas, 1 dari 16 poin  
**Total poin relatif:** 16  
**Sebaran ukuran:** S 4, M 4

| Paket | Nama | Tugas | Poin |
|---|---|---|---|
| INT-01 | Model dan skema | 1 | 1 |
| INT-03 | Settings | 1 | 3 |
| INT-04 | Logika inti (engine) | 2 | 2 |
| INT-08 | Job terjadwal dan event | 1 | 1 |
| INT-09 | Endpoint API | 1 | 3 |
| INT-10 | UI (bergantung keputusan frontend) | 1 | 3 |
| INT-11 | Uji integrasi dan penerimaan modul | 1 | 3 |

## INT-01 Model dan skema

**Kriteria selesai:** Struct Rust dibangkitkan dari JSON DocType (termasuk child table); tabel kompatibel dengan skema `tab<DocType>`; round-trip baca/tulis lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| INT-01-001 | selesai | Model 1 DocType (0 child table) untuk `erp_integrations` | S | 5 | `erp_integrations` | FRM-02-002, FRM-03-002 | Struct dibangkitkan di crates/erp_integrations/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |

## INT-03 Settings

**Kriteria selesai:** Nilai default dan validasi sama dengan Python; dibaca lewat API settings `frappe_core`.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| INT-03-001 | - | Settings: Plaid Settings | M | 5 | `erp_integrations` | INT-01-001, FRM-04-002 | 415 baris controller, 241 baris tes |

## INT-04 Logika inti (engine)

**Kriteria selesai:** Fungsi publik diport dengan unit test; untuk perhitungan uang/stok ada golden test yang dibandingkan dengan output Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| INT-04-001 | - | Port `erpnext_integrations/doctype/plaid_settings/plaid_connector.py` | S | 5 | `erp_integrations` | INT-01-001 | 92 baris Python |
| INT-04-002 | - | Port 1 file utilitas kecil | S | 5 | `erp_integrations` | INT-01-001 | 23 baris Python |

## INT-08 Job terjadwal dan event

**Kriteria selesai:** Terdaftar di scheduler/event bus `frappe_core`; idempoten bila diulang; dicatat di log job.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| INT-08-001 | - | Job hourly_maintenance: `erpnext.erpnext_integrations.doctype.plaid_settings.plaid_settings.automatic_synchronization` | S | 5 | `erp_integrations` | FRM-07-002 | - |

## INT-09 Endpoint API

**Kriteria selesai:** Kontrak request/response terdokumentasi; permission dicek; tes API lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| INT-09-001 | - | Endpoint API di `erpnext_integrations/doctype/plaid_settings/plaid_settings.py` (7) | M | 5 | `erp_integrations` | FRM-06-002 | add_bank_accounts, add_institution, enqueue_synchronization, get_link_token, get_link_token_for_update, get_plaid_configuration, update_bank_account_ids |

## INT-10 UI (bergantung keputusan frontend)

**Kriteria selesai:** Form/list berfungsi setara dengan JS lama sesuai keputusan frontend.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| INT-10-001 | - | UI form/list: Plaid Settings | M | 5 | `erp_integrations` | FRM-01-003 | 170 baris JS |

## INT-11 Uji integrasi dan penerimaan modul

**Kriteria selesai:** Alur bisnis utama modul berjalan ujung ke ujung di Rust dan hasilnya cocok dengan ERPNext Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| INT-11-001 | - | Uji alur ujung ke ujung modul ERPNext Integrations (differential test vs ERPNext Python) | M | 5 | `erp_integrations` | FRM-11-001 | - |
