# M01. Setup

Analisis modul: [../modules/01-setup.md](../modules/01-setup.md).  
Crate: `erp_setup` (fase 1), `erp_selling` (fase 3).  
Butuh crate lain selesai lebih dulu: `frappe_core`, `erp_accounts_core`, `erp_stock_core`, `erp_crm`, `erp_party`, `erp_transactions`.

**Jumlah tugas:** 86  
**Selesai:** 9 tugas, 11 dari 191 poin  
**Total poin relatif:** 191  
**Sebaran ukuran:** S 58, M 23, L 3, XL 2

| Paket | Nama | Tugas | Poin |
|---|---|---|---|
| SET-01 | Model dan skema | 2 | 4 |
| SET-02 | Master data | 25 | 74 |
| SET-03 | Settings | 2 | 6 |
| SET-04 | Logika inti (engine) | 9 | 21 |
| SET-05 | Dokumen transaksi | 1 | 20 |
| SET-08 | Job terjadwal dan event | 6 | 6 |
| SET-09 | Endpoint API | 14 | 18 |
| SET-10 | UI (bergantung keputusan frontend) | 26 | 34 |
| SET-11 | Uji integrasi dan penerimaan modul | 1 | 8 |

## SET-01 Model dan skema

**Kriteria selesai:** Struct Rust dibangkitkan dari JSON DocType (termasuk child table); tabel kompatibel dengan skema `tab<DocType>`; round-trip baca/tulis lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SET-01-001 | selesai | Model 39 DocType (11 child table) untuk `erp_setup` | M | 1 | `erp_setup` | FRM-02-002, FRM-03-002 | erp_setup: struct 40 DocType dibangkitkan dari JSON ERPNext; tabel PostgreSQL dibuat dari metadata dan round-trip semua DocType non-Single lulus. |
| SET-01-002 | selesai | Model 1 DocType (1 child table) untuk `erp_selling` | S | 3 | `erp_selling` | FRM-02-002, FRM-03-002 | Struct dibangkitkan di crates/erp_selling/doctypes (tools/sync_models.py); round-trip tests/models.rs (memory+PG). |

## SET-02 Master data

**Kriteria selesai:** Validasi, naming, default, dan permission sama dengan Python; hook controller diport; tes Python DocType ini diport dan lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SET-02-001 | dikerjakan | Master: Authorization Rule | S | 1 | `erp_setup` | SET-01-001, FRM-04-002 | erp_setup::controllers: validate_rule, duplikat, master_name diuji. Belum: tes Python lengkap. |
| SET-02-002 | selesai | Master: Branch | S | 1 | `erp_setup` | SET-01-001, FRM-04-002 | erp_setup: tanpa logika controller di Python; naming/default/permission generik dari JSON, round-trip teruji. |
| SET-02-003 | dikerjakan | Master: Brand | S | 1 | `erp_setup` | SET-01-001, FRM-04-002 | erp_setup::controllers: validate_item_defaults. Belum: get_brand_defaults, tes Python. |
| SET-02-004 | - | Master (pohon): Company | XL | 1 | `erp_setup` | SET-01-001, FRM-04-002, FRM-03-005 | 1338 baris controller, 707 baris tes |
| SET-02-005 | dikerjakan | Master: Currency Exchange | M | 1 | `erp_setup` | SET-01-001, FRM-04-002 | erp_setup::controllers: autoname dan validasi diuji. Belum: get_exchange_rate dan tes Python-nya. |
| SET-02-006 | dikerjakan | Master (pohon): Customer Group | M | 1 | `erp_setup` | SET-01-001, FRM-04-002, FRM-03-005 | erp_setup::controllers: pohon satu akar, akun pihak, credit limit, cek nama Customer. Belum: tes Python lengkap (butuh Customer dan Account). |
| SET-02-007 | dikerjakan | Master (pohon): Department | M | 1 | `erp_setup` | SET-01-001, FRM-04-002, FRM-03-005 | erp_setup::controllers: autoname singkatan Company, induk grup/satu company, rename diuji. Belum: get_children/add_node, delete_events. |
| SET-02-008 | selesai | Master: Designation | S | 1 | `erp_setup` | SET-01-001, FRM-04-002 | erp_setup: tanpa logika controller di Python; naming/default/permission generik dari JSON, round-trip teruji. |
| SET-02-009 | dikerjakan | Master: Driver | S | 1 | `erp_setup` | SET-01-001, FRM-04-002 | erp_setup::controllers: tanggal SIM dan user karyawan. Belum: alamat default transporter, tes Python. |
| SET-02-010 | - | Master: Email Digest | L | 1 | `erp_setup` | SET-01-001, FRM-04-002 | 1157 baris controller, 703 baris tes; child: Email Digest Recipient |
| SET-02-011 | - | Master (pohon): Employee | L | 1 | `erp_setup` | SET-01-001, FRM-04-002, FRM-03-005 | 926 baris controller, 921 baris tes; child: Employee Education, Employee External Work History, Employee Internal Work History |
| SET-02-012 | selesai | Master: Employee Group | S | 1 | `erp_setup` | SET-01-001, FRM-04-002 | Validasi karyawan ganda diport dan diuji. |
| SET-02-013 | dikerjakan | Master: Holiday List | M | 1 | `erp_setup` | SET-01-001, FRM-04-002 | erp_setup::controllers: validasi, total, urutan, hari libur mingguan, is_holiday diuji. Belum: hari libur nasional (pustaka holidays), API. |
| SET-02-014 | selesai | Master: Incoterm | S | 1 | `erp_setup` | SET-01-001, FRM-04-002 | erp_setup: tanpa logika controller di Python; naming/default/permission generik dari JSON, round-trip teruji. |
| SET-02-015 | dikerjakan | Master (pohon): Item Group | M | 1 | `erp_setup` | SET-01-001, FRM-04-002, FRM-03-005 | erp_setup::controllers: pohon, default, pajak ganda diuji. Belum: get_company_resolved_defaults, tes Python lengkap. |
| SET-02-016 | dikerjakan | Master: Party Type | S | 1 | `erp_setup` | SET-01-001, FRM-04-002 | erp_setup::controllers: cek GL Entry. Belum: get_party_type, tes. |
| SET-02-017 | selesai | Master: Quotation Lost Reason | S | 1 | `erp_setup` | SET-01-001, FRM-04-002 | erp_setup: tanpa logika controller di Python; naming/default/permission generik dari JSON, round-trip teruji. |
| SET-02-018 | dikerjakan | Master: Sales Partner | M | 1 | `erp_setup` | SET-01-001, FRM-04-002 | erp_setup::controllers: route unik, target, website https diuji. Belum: halaman web. |
| SET-02-019 | dikerjakan | Master (pohon): Sales Person | M | 1 | `erp_setup` | SET-01-001, FRM-04-002, FRM-03-005 | erp_setup::controllers: pohon, target, employee unik, penghalang nonaktif. Belum: dashboard, tes dengan transaksi. |
| SET-02-020 | dikerjakan | Master (pohon): Supplier Group | S | 1 | `erp_setup` | SET-01-001, FRM-04-002, FRM-03-005 | erp_setup::controllers: pohon, akun per company diuji. Belum: cek dengan Account sungguhan. |
| SET-02-021 | dikerjakan | Master: Terms and Conditions | M | 1 | `erp_setup` | SET-01-001, FRM-04-002 | erp_setup::controllers: modul berlaku dan validate_terms diuji. Belum: template Jinja. |
| SET-02-022 | dikerjakan | Master (pohon): Territory | S | 1 | `erp_setup` | SET-01-001, FRM-04-002, FRM-03-005 | erp_setup::controllers: pohon, target diuji. Belum: tes Python lengkap. |
| SET-02-023 | dikerjakan | Master: UOM | S | 1 | `erp_setup` | SET-01-001, FRM-04-002 | erp_setup::controllers: enabled dan merge. Belum: tes Python. |
| SET-02-024 | selesai | Master: UOM Conversion Factor | S | 1 | `erp_setup` | SET-01-001, FRM-04-002 | Validasi nilai, UOM beda, dan duplikat dua arah diport dan diuji. |
| SET-02-025 | selesai | Master: Vehicle | S | 1 | `erp_setup` | SET-01-001, FRM-04-002 | Validasi tanggal asuransi dan cek karbon diport dan diuji. |

## SET-03 Settings

**Kriteria selesai:** Nilai default dan validasi sama dengan Python; dibaca lewat API settings `frappe_core`.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SET-03-001 | - | Settings: Authorization Control | M | 1 | `erp_setup` | SET-01-001, FRM-04-002 | 331 baris controller, 296 baris tes |
| SET-03-002 | dikerjakan | Settings: Global Defaults | M | 1 | `erp_setup` | SET-01-001, FRM-04-002 | Default global dan aktivasi mata uang: crates/erp_setup/src/global_defaults.rs, tests/global_defaults.rs (memory+PG). Belum: property setter rounded total/in... |

## SET-04 Logika inti (engine)

**Kriteria selesai:** Fungsi publik diport dengan unit test; untuk perhitungan uang/stok ada golden test yang dibandingkan dengan output Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SET-04-001 | - | Port `setup/setup_wizard/operations/install_fixtures.py` | M | 1 | `erp_setup` | SET-01-001 | 600 baris Python |
| SET-04-002 | - | Port `setup/install.py` | M | 1 | `erp_setup` | SET-01-001 | 553 baris Python |
| SET-04-003 | - | Port `setup/setup_wizard/operations/taxes_setup.py` | M | 1 | `erp_setup` | SET-01-001 | 312 baris Python |
| SET-04-004 | - | Port `setup/utils.py` | M | 1 | `erp_setup` | SET-01-001 | 295 baris Python |
| SET-04-005 | - | Port `setup/setup_wizard/data/dashboard_charts.py` | M | 1 | `erp_setup` | SET-01-001 | 155 baris Python |
| SET-04-006 | - | Port `setup/setup_wizard/operations/defaults_setup.py` | S | 1 | `erp_setup` | SET-01-001 | 129 baris Python |
| SET-04-007 | - | Port `setup/setup_wizard/setup_wizard.py` | S | 1 | `erp_setup` | SET-01-001 | 94 baris Python |
| SET-04-008 | - | Port `setup/demo.py` | S | 1 | `erp_setup` | SET-01-001 | 83 baris Python |
| SET-04-009 | - | Port 7 file utilitas kecil | M | 1 | `erp_setup` | SET-01-001 | 210 baris Python |

## SET-05 Dokumen transaksi

**Kriteria selesai:** Siklus Draft -> Submit -> Cancel -> Amend berjalan; posting GL/stok (bila ada) identik dengan Python pada data uji (differential test); status dokumen sumber ikut ter-update; tes Python diport dan lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SET-05-001 | - | Transaksi: Transaction Deletion Record | XL | 1 | `erp_setup` | SET-01-001, FRM-04-002, SET-04-001, SET-04-002 | 1333 baris controller, 1436 baris tes; child: Transaction Deletion Record Details, Transaction Deletion Record Item, Transaction Deletion Record To Delete |

## SET-08 Job terjadwal dan event

**Kriteria selesai:** Terdaftar di scheduler/event bus `frappe_core`; idempoten bila diulang; dicatat di log job.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SET-08-001 | - | Job daily_maintenance: `erpnext.setup.doctype.company.company.cache_companies_monthly_sales_history` | S | 1 | `erp_setup` | FRM-07-002 | - |
| SET-08-002 | - | Job daily_maintenance: `erpnext.setup.doctype.email_digest.email_digest.send` | S | 1 | `erp_setup` | FRM-07-002 | - |
| SET-08-003 | - | Event `*`.validate -> `erpnext.setup.doctype.transaction_deletion_record.transaction_deletion_record.check_for_running_deletion_job` | S | 1 | `erp_setup` | FRM-04-005 | - |
| SET-08-004 | - | Event `User`.validate -> `erpnext.setup.doctype.employee.employee.validate_employee_role` | S | 1 | `erp_setup` | FRM-04-005 | - |
| SET-08-005 | - | Event `User`.on_update -> `erpnext.setup.doctype.employee.employee.update_preferred_email` | S | 1 | `erp_setup` | FRM-04-005 | - |
| SET-08-006 | - | Event `('Quotation', 'Sales Order', 'Delivery Note', 'Sales Invoice', 'POS Invoice', 'Supplier Quotation', 'Purchase Order', 'Purchase Receipt', 'Purchase Invoice', 'Material Request', 'Request for Quotation')`.validate -> `erpnext.setup.doctype.terms_and_conditions.terms_and_conditions.set_terms` | S | 1 | `erp_setup` | FRM-04-005 | - |

## SET-09 Endpoint API

**Kriteria selesai:** Kontrak request/response terdokumentasi; permission dicek; tes API lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SET-09-001 | - | Endpoint API di `setup/demo.py` (1) | S | 1 | `erp_setup` | FRM-06-002 | clear_demo_data |
| SET-09-002 | - | Endpoint API di `setup/doctype/company/company.py` (7) | M | 1 | `erp_setup` | FRM-06-002 | add_node, check_if_transactions_exist, create_default_tax_template, create_transaction_deletion_request, get_billing_shipping_address, get_children, get_defa... |
| SET-09-003 | - | Endpoint API di `setup/doctype/department/department.py` (2) | S | 1 | `erp_setup` | FRM-06-002 | add_node, get_children |
| SET-09-004 | - | Endpoint API di `setup/doctype/email_digest/email_digest.py` (2) | S | 1 | `erp_setup` | FRM-06-002 | get_digest_msg, send |
| SET-09-005 | - | Endpoint API di `setup/doctype/employee/employee.py` (4) | S | 1 | `erp_setup` | FRM-06-002 | create_user, deactivate_sales_person, get_children, get_contact_details |
| SET-09-006 | - | Endpoint API di `setup/doctype/global_defaults/global_defaults.py` (1) | S | 1 | `erp_setup` | FRM-06-002 | get_defaults |
| SET-09-007 | - | Endpoint API di `setup/doctype/holiday_list/holiday_list.py` (5) | S | 1 | `erp_setup` | FRM-06-002 | clear_table, get_events, get_local_holidays, get_supported_countries, get_weekly_off_dates |
| SET-09-008 | - | Endpoint API di `setup/doctype/item_group/item_group.py` (1) | S | 1 | `erp_setup` | FRM-06-002 | get_company_resolved_defaults |
| SET-09-009 | - | Endpoint API di `setup/doctype/party_type/party_type.py` (1) | S | 1 | `erp_setup` | FRM-06-002 | get_party_type |
| SET-09-010 | - | Endpoint API di `setup/doctype/sales_partner/sales_partner.py` (1) | S | 1 | `erp_setup` | FRM-06-002 | get_commission_rate |
| SET-09-011 | - | Endpoint API di `setup/doctype/sales_person/sales_person.py` (1) | S | 1 | `erp_setup` | FRM-06-002 | get_commission_rate |
| SET-09-012 | - | Endpoint API di `setup/doctype/terms_and_conditions/terms_and_conditions.py` (1) | S | 1 | `erp_setup` | FRM-06-002 | get_terms_and_conditions |
| SET-09-013 | - | Endpoint API di `setup/doctype/transaction_deletion_record/transaction_deletion_record.py` (9) | M | 1 | `erp_setup` | FRM-06-002 | export_to_delete_template, generate_to_delete_list, get_company_link_fields, get_doctypes_to_be_ignored, get_protected_doctypes, is_deletion_doc_running, pop... |
| SET-09-014 | - | Endpoint API di `setup/utils.py` (1) | S | 1 | `erp_setup` | FRM-06-002 | get_exchange_rate |

## SET-10 UI (bergantung keputusan frontend)

**Kriteria selesai:** Form/list berfungsi setara dengan JS lama sesuai keputusan frontend.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SET-10-001 | - | UI form/list: Authorization Rule | S | 1 | `erp_setup` | FRM-01-003 | 86 baris JS |
| SET-10-002 | - | UI form/list: Branch | S | 1 | `erp_setup` | FRM-01-003 | 6 baris JS |
| SET-10-003 | - | UI form/list: Brand | S | 1 | `erp_setup` | FRM-01-003 | 71 baris JS |
| SET-10-004 | - | UI form/list: Company | M | 1 | `erp_setup` | FRM-01-003 | 365 baris JS |
| SET-10-005 | - | UI form/list: Currency Exchange | S | 1 | `erp_setup` | FRM-01-003 | 33 baris JS |
| SET-10-006 | - | UI form/list: Customer Group | S | 1 | `erp_setup` | FRM-01-003 | 52 baris JS |
| SET-10-007 | - | UI form/list: Department | S | 1 | `erp_setup` | FRM-01-003 | 51 baris JS |
| SET-10-008 | - | UI form/list: Designation | S | 1 | `erp_setup` | FRM-01-003 | 6 baris JS |
| SET-10-009 | - | UI form/list: Driver | S | 1 | `erp_setup` | FRM-01-003 | 44 baris JS |
| SET-10-010 | - | UI form/list: Email Digest | S | 1 | `erp_setup` | FRM-01-003 | 37 baris JS |
| SET-10-011 | - | UI form/list: Employee | M | 1 | `erp_setup` | FRM-01-003 | 340 baris JS |
| SET-10-012 | - | UI form/list: Employee Group | S | 1 | `erp_setup` | FRM-01-003 | 4 baris JS |
| SET-10-013 | - | UI form/list: Global Defaults | S | 1 | `erp_setup` | FRM-01-003 | 27 baris JS |
| SET-10-014 | - | UI form/list: Holiday List | S | 1 | `erp_setup` | FRM-01-003 | 122 baris JS |
| SET-10-015 | - | UI form/list: Incoterm | S | 1 | `erp_setup` | FRM-01-003 | 8 baris JS |
| SET-10-016 | - | UI form/list: Item Group | M | 1 | `erp_setup` | FRM-01-003 | 302 baris JS |
| SET-10-017 | - | UI form/list: Party Type | S | 1 | `erp_setup` | FRM-01-003 | 15 baris JS |
| SET-10-018 | - | UI form/list: Sales Partner | S | 1 | `erp_setup` | FRM-01-003 | 31 baris JS |
| SET-10-019 | - | UI form/list: Sales Person | S | 1 | `erp_setup` | FRM-01-003 | 82 baris JS |
| SET-10-020 | - | UI form/list: Supplier Group | S | 1 | `erp_setup` | FRM-01-003 | 52 baris JS |
| SET-10-021 | - | UI form/list: Terms and Conditions | S | 1 | `erp_setup` | FRM-01-003 | 6 baris JS |
| SET-10-022 | - | UI form/list: Territory | S | 1 | `erp_setup` | FRM-01-003 | 39 baris JS |
| SET-10-023 | - | UI form/list: Transaction Deletion Record | M | 1 | `erp_setup` | FRM-01-003 | 351 baris JS |
| SET-10-024 | - | UI form/list: UOM | S | 1 | `erp_setup` | FRM-01-003 | 2 baris JS |
| SET-10-025 | - | UI form/list: UOM Conversion Factor | S | 1 | `erp_setup` | FRM-01-003 | 6 baris JS |
| SET-10-026 | - | UI form/list: Vehicle | S | 1 | `erp_setup` | FRM-01-003 | 6 baris JS |

## SET-11 Uji integrasi dan penerimaan modul

**Kriteria selesai:** Alur bisnis utama modul berjalan ujung ke ujung di Rust dan hasilnya cocok dengan ERPNext Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| SET-11-001 | - | Uji alur ujung ke ujung modul Setup (differential test vs ERPNext Python) | L | 3 | `erp_selling` | SET-05-001, FRM-11-001 | - |
