# Sesi crm-projects: CRM, Projects, Support, Maintenance, Quality

Branch: `claude/crm-projects-ccf7c8`. Crate yang diubah: `erp_crm`, `erp_projects`, `erp_support`,
`erp_maintenance`, `erp_quality`. `status.json`, `HANDOVER.md`, `Cargo.toml` workspace, dan `data/*.json`
tidak diubah; tabel di bawah untuk disalin ke sana.

CI menjalankan fmt, clippy `-D warnings`, serta tes di memori dan PostgreSQL 18. Kolom "Sha CI" adalah commit
hijau pertama yang memuat pekerjaan itu:

| Sha CI | Isi |
|---|---|
| `0f4af6b` | CRM (Lead, Opportunity, Prospect, Contract, Campaign, CRM Settings, job) dan Projects |
| `877fdb3` | Support |
| `c51d34f` | Maintenance dan Quality |
| `9cf0a3d` | Appointment, Email Campaign, event Event/Contact |

## CI terhenti (23 Des 2026, sore)

Run 51288752394 (`560c7d3`) tidak dijalankan GitHub: "recent account payments have failed or your spending limit
needs to be increased". Ini setelan Billing akun, bukan kegagalan kode. Run terakhir yang hijau: `e2e4edc`.
`560c7d3` dan commit sesudahnya **belum dikompilasi atau diuji**.

## Laporan (batch kedua)

| ID | Status | Sha CI | Catatan |
|---|---|---|---|
| CRM-07-001, 002, 004 sampai 007, 009 | selesai | `e2e4edc` | Script Report diport dan diuji (memori dan PostgreSQL). |
| CRM-07-003, 008 | dikerjakan | `e2e4edc` | Butuh DocType Communication; diuji dengan definisi tiruan di tes, di produksi hasilnya kosong sampai inti punya DocType itu. |
| PRJ-07-001 sampai 005 | dikerjakan | belum | Kode dan tes ada di `560c7d3`, belum pernah dikompilasi. |

Belum dikerjakan: laporan Support (SUP-07-001 sampai 004), Maintenance (MNT-07-001), Quality (QMS-07-001),
endpoint `/api/method`, costing Project (PRJ-04), dan mapper (CRM-06).

Status: `selesai` = controller/fungsi diport dan diuji; `dikerjakan` = sebagian (yang belum ada di catatan).
Baris yang tidak disebut tetap seperti di `status.json`.

## CRM

| ID | Status | Sha CI | Catatan |
|---|---|---|---|
| CRM-02-001 | dikerjakan | `9cf0a3d` | Appointment: validasi, kapasitas, Lead/Customer, agen, Event, portal. Belum: email konfirmasi, token verifikasi, halaman portal. |
| CRM-02-002 | dikerjakan | `0f4af6b` | Campaign. |
| CRM-02-004 | dikerjakan | `0f4af6b` | Contract Template tanpa Jinja penuh. |
| CRM-02-005 | dikerjakan | `9cf0a3d` | Email Campaign: validasi dan status lengkap. Tes pengiriman email belum (tidak ada Communication/Email Template di inti). |
| CRM-02-006 | dikerjakan | `0f4af6b` | Lead. Belum: `onload`, `create_prospect_and_contact`, `get_lead_details`, salin komentar/komunikasi. |
| CRM-02-008 | dikerjakan | `0f4af6b` | Opportunity; mapper ke dokumen penjualan/pembelian belum. |
| CRM-02-011 | dikerjakan | `0f4af6b` | Prospect. |
| CRM-03-002 | dikerjakan | `0f4af6b` | CRM Settings. |
| CRM-04-001 | dikerjakan | `9cf0a3d` | `crm/utils.py`: job Event hari ini, Prospect pada Event, telepon Lead. Belum: event Communication, catatan (`add_note` dkk.), `get_open_activities`, `copy_comments`, `link_open_*`. |
| CRM-04-003 | dikerjakan | `0f4af6b` | Hanya `make_opportunity`. |
| CRM-04-005 | dikerjakan | `0f4af6b` | Nomor telepon diport; `get_last_issue_from_customer` dan `get_scheduled_employees_for_popup` belum. |
| CRM-05-001 | dikerjakan | `0f4af6b` | Contract. |
| CRM-05-002 | selesai | `0f4af6b` | Contract Fulfilment Checklist. |
| CRM-06-002 | selesai | `0f4af6b` | Lead ke Opportunity. |
| CRM-06-009 | selesai | `0f4af6b` | Prospect ke Opportunity. |
| CRM-08-001 | selesai | `9cf0a3d` | Janji portal yang kedaluwarsa. |
| CRM-08-002 | selesai | `0f4af6b` | `auto_close_opportunity`. |
| CRM-08-003 | selesai | `0f4af6b` | `update_status_for_contracts`. |
| CRM-08-005 | selesai | `9cf0a3d` | `set_email_campaign_status`. |
| CRM-08-006 | selesai | `0f4af6b` | Buka Lead/Opportunity dari Event hari ini. |
| CRM-08-009 | selesai | `9cf0a3d` | `Event.after_insert`. |
| CRM-08-011 | dikerjakan | `9cf0a3d` | `Contact.validate`; `link_existing_conversations` (Telephony) belum. |
| CRM-09-001, 09-002, 09-006, 09-007 | dikerjakan | `0f4af6b` | Fungsi Rust ada (`get_item_details` belum), belum didaftarkan ke `/api/method`. |

Dilewati:

- CRM-06-001, 06-003 sampai 06-008: tujuan mapper (Customer, Quotation, RFQ, Supplier Quotation) ada di lapisan lain.
- CRM-08-004, 08-007, 08-008, 08-010, 08-012: butuh Communication, Email Template, antrean email, Email
  Unsubscribe, atau Contact Us Settings yang belum ada di inti.
- CRM-04-002, 04-006, CRM-09-003 sampai 09-005, 09-008, 09-009, UI (10), differential test (11).

## Projects

| ID | Status | Sha CI | Catatan |
|---|---|---|---|
| PRJ-02-003 | dikerjakan | `0f4af6b` | Project. Belum: biaya pembelian/penjualan/material (`ProjectCostQueries`), DocShare, email sambutan. |
| PRJ-02-006 | dikerjakan | `0f4af6b` | Task (pohon, dependensi, penjadwalan ulang). |
| PRJ-05-001 | selesai | `0f4af6b` | Project Update (tanpa logika Python). |
| PRJ-05-002 | dikerjakan | `0f4af6b` | Timesheet. Belum: `make_sales_invoice`, pemeriksaan akses. |
| PRJ-06-001 | selesai | `0f4af6b` | `make_timesheet` dari Task. |
| PRJ-08-004 | selesai | `0f4af6b` | `set_tasks_as_overdue`. |
| PRJ-09-006, 09-007 | dikerjakan | `0f4af6b` | Sebagian fungsi (`set_multiple_status`, `check_if_child_exists`, `get_activity_cost`), belum di `/api/method`. |

Dilewati: PRJ-04 (costing dan overview, butuh Sales/Purchase Invoice dan stok), PRJ-08-001/002/003/005/006
(email dan penagihan), PRJ-09-001 sampai 005 dan 008, UI (10), differential test (11).

## Support

| ID | Status | Sha CI | Catatan |
|---|---|---|---|
| SUP-02-001 | dikerjakan | `877fdb3` | Issue. Belum: perilaku dari Communication, `split_issue`. |
| SUP-02-004 | dikerjakan | `877fdb3` | SLA. Kondisi SLA tidak dievaluasi (tanpa `safe_eval`; SLA berkondisi tidak pernah dipilih). |
| SUP-02-005 | selesai | `877fdb3` | Warranty Claim (peringatan Serial No hanya `msgprint` di Python). |
| SUP-06-002 | selesai | `c51d34f` | Ada di `erp_maintenance::visit::make_visit_from_warranty_claim`. |
| SUP-08-001, 08-002, 08-003 | selesai | `877fdb3` | Tiga job terjadwal. |
| SUP-08-004 | dikerjakan | `877fdb3` | `apply` hanya untuk Issue, bukan `*`. |
| SUP-08-008 | selesai | `877fdb3` | `Contact.on_trash`. |
| SUP-09-001 | dikerjakan | `877fdb3` | `set_status`, `set_multiple_status` sebagai fungsi, belum di `/api/method`. |

Dilewati: SUP-04-001, SUP-06-001 (Task ada di lapisan di atas Support), SUP-07 (laporan), SUP-08-005/006/007
(Communication), SUP-09-002, UI (10), differential test (11).

## Maintenance

| ID | Status | Sha CI | Catatan |
|---|---|---|---|
| MNT-05-001 | dikerjakan | `c51d34f` | Maintenance Schedule. Belum: alamat/kontak bawaan (`set_customer_details`). |
| MNT-05-002 | dikerjakan | `c51d34f` | Maintenance Visit, hal yang sama. |
| MNT-06-001 | selesai | `c51d34f` | `make_maintenance_visit` dari jadwal. |
| MNT-09-001 | dikerjakan | `c51d34f` | Kelima fungsi ada, belum di `/api/method`. |

Dilewati: MNT-07-001 (laporan), UI (10), differential test (11).

`erp_maintenance` mendapat dev-dependency `erp-support` (tes klaim garansi); `Cargo.lock` ikut berubah satu baris.

## Quality Management

| ID | Status | Sha CI | Catatan |
|---|---|---|---|
| QMS-02-007 | selesai | `c51d34f` | Semua tes `test_quality_procedure.py` diport; tampilan pohon termasuk QMS-10-007. |
| QMS-09-001 | dikerjakan | `c51d34f` | `set_parameters` di `/api/method/erpnext.quality_management.doctype.quality_feedback.quality_feedback.set_parameters` (POST, `docs`); kontrak asli lewat `run_doc_method` yang belum ada di inti. |
| QMS-09-002 | selesai | `c51d34f` | `add_node` dan `get_children` (sudah ada sebelumnya, tes lulus). |

Dilewati: QMS-07-001 (laporan), UI (10), differential test (11).

## Permintaan untuk `frappe_core`

1. Baris anak `autoname: autoincrement` (CRM Note, Prospect Opportunity): inti memberi nama hash, sedangkan
   skema PostgreSQL membuat `name` bigint, sehingga insert gagal. Sementara ini `erp_crm::register` mengosongkan
   `autoname` kedua DocType itu.
2. `run_doc_method` (method dokumen dari form): dipakai QMS-09-001 dan catatan CRM.
3. DocType Communication, Email Template, Email Queue, Email Unsubscribe, Contact Us Settings untuk event yang
   dilewati di atas.
4. Evaluator ekspresi (`safe_eval`) dan template (Jinja) untuk kondisi SLA dan Contract Template.
