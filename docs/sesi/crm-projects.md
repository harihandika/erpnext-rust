# Sesi crm-projects: CRM, Projects, Support, Maintenance, Quality

Branch: `claude/crm-projects-ccf7c8`. Crate yang diubah: `erp_crm`, `erp_projects`, `erp_support`,
`erp_maintenance`, `erp_quality`. `status.json`, `HANDOVER.md`, `Cargo.toml` workspace, dan `data/*.json`
tidak diubah; tabel di bawah untuk disalin ke sana.

## Status CI

Terverifikasi sampai `65de849` (run 51344458984): fmt dan clippy `-D warnings` lulus, semua tes kelima crate
lulus di memori dan PostgreSQL 18 (824 baris `ok` untuk seluruh workspace). Tidak ada lagi tugas yang menunggu
verifikasi CI.

Run itu **tetap merah** karena tes di luar crate sesi ini kehabisan lock PostgreSQL ("out of shared memory /
max_locks_per_transaction"): `erp-accounts --test banking` dan `erp-stock --test stock_entry`. Penyebabnya
`test_store` membuat seluruh skema per tes dan runner repo publik menjalankan lebih banyak tes sekaligus. Di
crate sesi ini tes DB diserialkan per file (`static DB: Mutex`). Perbaikan menyeluruh ada di `frappe_core`
atau `ci.yml` (`max_locks_per_transaction`).

Sha hijau pertama untuk batch awal: `0f4af6b` (CRM, Projects), `877fdb3` (Support), `c51d34f` (Maintenance,
Quality), `9cf0a3d` (Appointment, Email Campaign, event), `e2e4edc` (laporan CRM). Pekerjaan sesudahnya
(`560c7d3` sampai `65de849`) terverifikasi pada run di atas.

Status: `selesai` = diport dan diuji; `dikerjakan` = sebagian, atau belum punya tes (lihat catatan).
Tugas yang tidak disebut tetap seperti di `status.json`.

## CRM

| ID | Status | Catatan |
|---|---|---|
| CRM-02-001 | dikerjakan | Appointment. Belum: email konfirmasi, token verifikasi, halaman portal. |
| CRM-02-002 | selesai | Campaign dan UTM Campaign. |
| CRM-02-004 | dikerjakan | Contract Template tanpa Jinja penuh. |
| CRM-02-005 | dikerjakan | Email Campaign; pengiriman email belum. |
| CRM-02-006 | dikerjakan | Lead. Belum: `onload`, teks alamat dan template pajak di `get_lead_details`. |
| CRM-02-008 | dikerjakan | Opportunity. Belum: `onload`, Party Specific Item, `address_display`, salin email. |
| CRM-02-011 | dikerjakan | Prospect. Belum: `onload`, salin email. |
| CRM-03-002 | selesai | CRM Settings, termasuk Custom Field `crm_deal`. |
| CRM-04-001 | dikerjakan | `crm/utils.py`. Belum: salin email dan `link_existing_conversations`. |
| CRM-04-002 | selesai | `frappe_crm_api.py`. |
| CRM-04-003 | dikerjakan | Mapper Lead. Belum: `make_lead_from_communication`. |
| CRM-04-004 | dikerjakan | Mapper Opportunity. Belum: `make_opportunity_from_communication`. |
| CRM-04-005 | selesai | `crm/doctype/utils.py`. |
| CRM-05-001 | dikerjakan | Contract. Belum: akses per jenis pihak. |
| CRM-05-002 | selesai | Contract Fulfilment Checklist. |
| CRM-06-001, 003 sampai 008 | dikerjakan | Mapper menghasilkan dokumen belum tersimpan. Belum: `set_missing_values`, pajak, total; sebagian belum diuji langsung. |
| CRM-06-002, 009 | selesai | Ke Opportunity. |
| CRM-07-001, 002, 004 sampai 007, 009 | selesai | Laporan. |
| CRM-07-003, 008 | dikerjakan | Butuh DocType Communication (diuji dengan definisi tiruan). |
| CRM-08-001, 002, 003, 005, 006, 009 | selesai | Job dan event. |
| CRM-08-007, 008, 010, 012 | dikerjakan | Handler diport; baru berjalan setelah DocType Communication, Contact Us Settings, atau Email Unsubscribe ada. |
| CRM-08-011 | dikerjakan | `Contact.validate`; percakapan Telephony belum. |
| CRM-09-001, 002, 003, 006, 007, 008, 009 | selesai | Terdaftar di `/api/method`. |
| CRM-09-004 | dikerjakan | Tanpa `make_lead_from_communication`. |

Tidak bisa dikerjakan: CRM-08-004 (kirim email), CRM-09-005 (Communication). Belum: CRM-04-006 (metadata
dashboard, tanpa logika), UI (10), differential test (11).

## Projects

| ID | Status | Catatan |
|---|---|---|
| PRJ-02-003 | dikerjakan | Project, biaya, DocShare pengguna. Belum: email, `onload`, portal. |
| PRJ-02-006 | dikerjakan | Task. Belum: izin Web Form. |
| PRJ-04-001 sampai 010 | dikerjakan | Costing dan overview diport; baru diuji lewat panggilan endpoint, belum dengan Sales/Purchase Invoice dan stok. |
| PRJ-05-001 | selesai | Project Update. |
| PRJ-05-002 | dikerjakan | Timesheet, akses, `make_sales_invoice` (tanpa tes khusus dan `set_missing_values`). |
| PRJ-06-001 | selesai | `make_timesheet`. |
| PRJ-07-001 sampai 005 | selesai | Laporan. |
| PRJ-08-004 | selesai | `set_tasks_as_overdue`. |
| PRJ-08-005 | dikerjakan | `update_project_sales_billing` terdaftar, tanpa tes khusus. |
| PRJ-09-001 sampai 003, 005 sampai 008 | dikerjakan | Terdaftar di `/api/method`; sebagian endpoint belum diuji. |
| PRJ-09-004 | dikerjakan | Tanpa `create_kanban_board_if_not_exists` (Kanban Board belum ada di inti). |

Tidak bisa dikerjakan: PRJ-08-001, 002, 003, 006 (email). Belum: PRJ-04-011 (metadata dashboard), UI (10),
differential test (11).

## Support

| ID | Status | Catatan |
|---|---|---|
| SUP-02-001 | dikerjakan | Issue. Belum: perilaku dari Communication, `split_issue`. |
| SUP-02-004 | dikerjakan | SLA. Kondisi tidak dievaluasi (tanpa `safe_eval`). |
| SUP-02-005 | selesai | Warranty Claim, termasuk detail pelanggan bawaan. |
| SUP-06-001 | selesai | `make_task`. |
| SUP-06-002 | selesai | Di `erp_maintenance::visit`. |
| SUP-07-001 sampai 004 | selesai | Laporan. |
| SUP-08-001, 002, 003, 008 | selesai | Job dan `Contact.on_trash`. |
| SUP-08-004 | dikerjakan | `apply` hanya untuk Issue, bukan `*`. |
| SUP-08-006 | dikerjakan | `set_first_response_time`; berjalan setelah DocType Communication ada. |
| SUP-09-001 | dikerjakan | Tanpa `split_issue` dan `make_issue_from_communication`. |
| SUP-09-002 | dikerjakan | Terdaftar; `get_user_time` memakai waktu sistem. |

Tidak bisa dikerjakan: SUP-08-005, 007 (perilaku Communication inti). Belum: SUP-04-001 (metadata), UI (10),
differential test (11).

## Maintenance

| ID | Status | Catatan |
|---|---|---|
| MNT-05-001, 002 | dikerjakan | Schedule dan Visit, termasuk detail pelanggan. Belum: `address_display`, method dokumen dari form. |
| MNT-06-001 | selesai | `make_maintenance_visit`. |
| MNT-07-001 | selesai | Laporan. |
| MNT-09-001 | dikerjakan | Terdaftar kecuali method dokumen (butuh `run_doc_method`). |

`erp_maintenance` dan `erp_crm` kini bergantung pada `erp_support` (helper detail pelanggan).

## Quality Management

| ID | Status | Catatan |
|---|---|---|
| QMS-02-007 | selesai | Quality Procedure, termasuk pohon (QMS-10-007). |
| QMS-07-001 | selesai | Laporan. |
| QMS-09-001 | dikerjakan | `set_parameters` di `/api/method`; kontrak asli lewat `run_doc_method`. |
| QMS-09-002 | selesai | `add_node` dan `get_children`. |

## Permintaan untuk `frappe_core` dan CI

1. `test_store`/CI: PostgreSQL kehabisan lock saat tes paralel (lihat Status CI).
2. DocType Communication (beserta event status), Email Template, Email Queue, Email Unsubscribe, Contact Us
   Settings, dan fasilitas kirim email.
3. `run_doc_method`: QMS-09-001, catatan CRM, Maintenance (`generate_schedule`,
   `validate_end_date_visits`, `get_pending_data`).
4. `safe_eval` dan Jinja: kondisi SLA, Contract Template, `address_display`.
5. Baris anak `autoname: autoincrement`: inti memberi nama hash, skema PostgreSQL membuat `name` bigint.
   Sementara `erp_crm::register` mengosongkan `autoname` CRM Note dan Prospect Opportunity.
6. Kanban Board, custom field SLA untuk DocType selain Issue, zona waktu per pengguna.
