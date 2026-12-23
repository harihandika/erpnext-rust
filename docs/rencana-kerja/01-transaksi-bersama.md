# 01. Mesin transaksi bersama (`erp_transactions`)

Port `erpnext/controllers` dan fungsi transaksi lintas modul. Latar belakang ada di [../01-mesin-transaksi-bersama.md](../01-mesin-transaksi-bersama.md).

**Jumlah tugas:** 40  
**Selesai:** 6 tugas, 13 dari 275 poin  
**Total poin relatif:** 275  
**Sebaran ukuran:** S 19, M 4, L 8, XL 9

| Paket | Nama | Tugas | Poin |
|---|---|---|---|
| TRX-04 | Logika inti (engine) | 23 | 244 |
| TRX-06 | Pemetaan antar dokumen | 3 | 3 |
| TRX-08 | Job terjadwal dan event | 1 | 1 |
| TRX-09 | Endpoint API | 12 | 19 |
| TRX-11 | Uji integrasi dan penerimaan modul | 1 | 8 |

## TRX-04 Logika inti (engine)

**Kriteria selesai:** Fungsi publik diport dengan unit test; untuk perhitungan uang/stok ada golden test yang dibandingkan dengan output Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| TRX-04-001 | dikerjakan | Port `accounts_controller.py`: AccountsController: mata uang, kurs, pihak, jadwal pembayaran, uang muka, pembulatan | XL | 2 | `erp_transactions` | FRM-04-002, FRM-02-005 | 23 Des 2026 (sesi trx-engine): Ada: mata uang dan kurs price list, `get_exchange_rate`, jadwal pembayaran dan jatuh tempo (golden 600 kasus), validasi pihak,... |
| TRX-04-002 | - | Port `subcontracting_controller.py`: SubcontractingController: bahan dikirim/diterima subkontraktor | XL | 4 | `erp_subcontracting` | FRM-04-002, FRM-02-005 | 2278 baris Python |
| TRX-04-003 | dikerjakan | Port `buying_controller.py`: BuyingController: validasi pembelian, landed cost, valuasi item masuk, aset dari pembelian | XL | 2 | `erp_transactions` | FRM-04-002, FRM-02-005, TRX-04-005 | 23 Des 2026 (sesi trx-engine): Ada: `update_valuation_rate` dan aturan barang ditolak (golden 500 kasus). Belum: transfer internal, retur barang ditolak, ser... |
| TRX-04-004 | - | Port `sales_and_purchase_return.py`: Retur penjualan/pembelian, credit/debit note | XL | 2 | `erp_transactions` | FRM-04-002, FRM-02-005 | 2066 baris Python |
| TRX-04-005 | dikerjakan | Port `stock_controller.py`: StockController: posting SLE, GL perpetual inventory, serial/batch, Quality Inspection | XL | 2 | `erp_transactions` | FRM-04-002, FRM-02-005 | 23 Des 2026 (sesi trx-engine): Ada: item harus ada, faktor konversi, rate per satuan stok, item dari customer, peringatan rate nol, validasi gudang, status C... |
| TRX-04-006 | dikerjakan | Port `selling_controller.py`: SellingController: validasi penjualan, harga di bawah valuasi, Sales Team | XL | 2 | `erp_transactions` | FRM-04-002, FRM-02-005, TRX-04-005 | 23 Des 2026 (sesi trx-engine): Ada: komisi dan kontribusi tim sales (golden 400 kasus), batas diskon, harga jual minimum, item ganda, gudang customer, custom... |
| TRX-04-007 | dikerjakan | Port `taxes_and_totals.py`: Hitung baris, diskon, pajak berantai, pembulatan, grand total (juga dipakai frontend) | XL | 2 | `erp_transactions` | FRM-04-002, FRM-02-005 | erp_transactions::taxes_and_totals: port calculate_taxes_and_totals (baris, margin/diskon, pajak berantai dan inklusif, diskon tambahan, pembulatan, grand to... |
| TRX-04-008 | - | Port `queries.py`: Query pencarian Link field (item, customer, batch, akun, dll.) | XL | 2 | `erp_transactions` | FRM-04-002, FRM-02-005 | 1566 baris Python |
| TRX-04-009 | - | Port `subcontracting_inward_controller.py`: Subkontrak masuk (bahan dari pelanggan) | L | 4 | `erp_subcontracting` | FRM-04-002, FRM-02-005 | 1441 baris Python |
| TRX-04-010 | dikerjakan | Port `status_updater.py`: StatusUpdater berbasis konfigurasi: per_billed, per_delivered, per_received | L | 2 | `erp_transactions` | FRM-04-002, FRM-02-005 | erp_transactions::status_updater: status_map 14 DocType (cocok 2100 kasus terhadap kondisi Python asli), get_status/set_status, update_qty (dua sumber, cance... |
| TRX-04-011 | - | Port `transaction_base.py`: TransactionBase: validasi UOM, tanggal, dan dasar semua transaksi | L | 2 | `erp_transactions` | FRM-04-002, FRM-02-005 | 797 baris Python |
| TRX-04-012 | - | Port `trends.py`: logika transaksi bersama | L | 2 | `erp_transactions` | FRM-04-002, FRM-02-005 | 683 baris Python |
| TRX-04-013 | - | Port `item_variant.py`: logika transaksi bersama | L | 2 | `erp_transactions` | FRM-04-002, FRM-02-005 | 642 baris Python |
| TRX-04-014 | - | Port `budget_controller.py`: logika transaksi bersama | M | 2 | `erp_transactions` | FRM-04-002, FRM-02-005 | 486 baris Python |
| TRX-04-015 | - | Port `website_list_for_contact.py`: logika transaksi bersama | M | 2 | `erp_transactions` | FRM-04-002, FRM-02-005 | 421 baris Python |
| TRX-04-016 | - | Port `ledger_preview.py`: logika transaksi bersama | M | 2 | `erp_transactions` | FRM-04-002, FRM-02-005 | 234 baris Python |
| TRX-04-017 | - | Port `item_close.py`: logika transaksi bersama | M | 2 | `erp_transactions` | FRM-04-002, FRM-02-005 | 158 baris Python |
| TRX-04-018 | - | Port `linked_company_permission.py`: logika transaksi bersama | S | 2 | `erp_transactions` | FRM-04-002, FRM-02-005 | 110 baris Python |
| TRX-04-019 | - | Port `draft_links.py`: logika transaksi bersama | S | 2 | `erp_transactions` | FRM-04-002, FRM-02-005 | 56 baris Python |
| TRX-04-020 | - | Port `print_settings.py`: logika transaksi bersama | S | 2 | `erp_transactions` | FRM-04-002, FRM-02-005 | 54 baris Python |
| TRX-04-021 | - | Port `mapper.py`: logika transaksi bersama | S | 2 | `erp_transactions` | FRM-04-002, FRM-02-005 | 25 baris Python |
| TRX-04-022 | dikerjakan | Port `get_item_details.py`: get_item_details: default item, harga, UOM, gudang, pajak per baris | XL | 2 | `erp_transactions` | TRX-04-001 | 23 Des 2026 (sesi trx-engine): Ada: default item/grup/brand, akun, cost center, gudang, UOM, template pajak item dan `item_tax_rate`, kode item pihak, harga ... |
| TRX-04-023 | dikerjakan | Port `utils.py`: Pricing Rule dan Promotional Scheme | L | 2 | `erp_transactions` | TRX-04-001 | 23 Des 2026 (sesi trx-engine): Ada: cari, saring, dan terapkan Pricing Rule per item (diskon, rate, margin, barang gratis), dipakai `get_item_details`; atura... |

## TRX-06 Pemetaan antar dokumen

**Kriteria selesai:** Pemetaan berbasis metadata (dokumen generik), tanpa dependensi crate ke modul sumber; hasil sama dengan `get_mapped_doc` Python untuk data uji.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| TRX-06-001 | - | `make_return_doc` (sales_and_purchase_return.py) | S | 2 | `erp_transactions` | TRX-04-004 | Pemetaan bagian dari controller; DocType sumber/tujuan ditentukan saat runtime |
| TRX-06-002 | - | `make_rm_stock_entry` (subcontracting_controller.py) | S | 4 | `erp_subcontracting` | TRX-04-002 | Pemetaan bagian dari controller; DocType sumber/tujuan ditentukan saat runtime |
| TRX-06-003 | - | `make_return_stock_entry_for_subcontract` (subcontracting_controller.py) | S | 4 | `erp_subcontracting` | TRX-04-002 | Pemetaan bagian dari controller; DocType sumber/tujuan ditentukan saat runtime |

## TRX-08 Job terjadwal dan event

**Kriteria selesai:** Terdaftar di scheduler/event bus `frappe_core`; idempoten bila diulang; dicatat di log job.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| TRX-08-001 | selesai | Job daily_maintenance: `erpnext.controllers.accounts_controller.update_invoice_status` | S | 2 | `erp_transactions` | FRM-07-002 | 23 Des 2026 (sesi trx-engine): Terdaftar lewat `erp_transactions::register`, diuji (termasuk diulang). Log job ditulis scheduler `frappe_core`. |

## TRX-09 Endpoint API

**Kriteria selesai:** Kontrak request/response terdokumentasi; permission dicek; tes API lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| TRX-09-001 | - | Endpoint API di `accounts_controller.py` (4) | S | 2 | `erp_transactions` | FRM-06-002 | apply_shipping_rule, get_missing_company_details, set_advances, update_company_master_and_address |
| TRX-09-002 | selesai | Endpoint API di `draft_links.py` (1) | S | 2 | `erp_transactions` | FRM-06-002 | 23 Des 2026 (sesi trx-engine): `get_existing_drafts` di `api`, izin dicek. |
| TRX-09-003 | - | Endpoint API di `item_close.py` (1) | S | 2 | `erp_transactions` | FRM-06-002 | update_closed_status |
| TRX-09-004 | - | Endpoint API di `item_variant.py` (4) | S | 2 | `erp_transactions` | FRM-06-002 | create_variant, create_variant_doc_for_quick_entry, enqueue_multiple_variant_creation, get_variant |
| TRX-09-005 | selesai | Endpoint API di `queries.py` (28) | L | 2 | `erp_transactions` | FRM-06-002 | 23 Des 2026 (sesi trx-engine): Ke-28 query di `queries`, terdaftar sebagai search query field Link dan fungsi whitelist; semuanya diuji. Urutan dan halaman d... |
| TRX-09-006 | selesai | Endpoint API di `sales_and_purchase_return.py` (3) | S | 2 | `erp_transactions` | FRM-06-002 | 23 Des 2026 (sesi trx-engine): `get_payment_data`, `get_invoice_item_returned_qty`, `is_invoice_returnable`. |
| TRX-09-007 | - | Endpoint API di `selling_controller.py` (1) | S | 2 | `erp_transactions` | FRM-06-002 | process_item_selection |
| TRX-09-008 | dikerjakan | Endpoint API di `stock_controller.py` (5) | S | 2 | `erp_transactions` | FRM-06-002 | 23 Des 2026 (sesi trx-engine): Ada: `check_item_quality_inspection`. Belum: `make_quality_inspections` (membuat dokumen) dan tiga preview ledger (butuh forma... |
| TRX-09-009 | - | Endpoint API di `subcontracting_controller.py` (2) | S | 4 | `erp_subcontracting` | FRM-06-002 | get_current_stock, get_materials_from_supplier |
| TRX-09-010 | - | Endpoint API di `subcontracting_inward_controller.py` (1) | S | 4 | `erp_subcontracting` | FRM-06-002 | get_fg_reference_names |
| TRX-09-011 | selesai | Endpoint API di `taxes_and_totals.py` (2) | S | 2 | `erp_transactions` | FRM-06-002 | 23 Des 2026 (sesi trx-engine): `get_round_off_applicable_accounts`, `get_rounding_tax_settings` di `api`; kontrak di dokumentasi modul, butuh login, diuji le... |
| TRX-09-012 | selesai | Endpoint API di `trends.py` (1) | S | 2 | `erp_transactions` | FRM-06-002 | 23 Des 2026 (sesi trx-engine): `get_period_date_ranges`, sama seperti di atas. |

## TRX-11 Uji integrasi dan penerimaan modul

**Kriteria selesai:** Alur bisnis utama modul berjalan ujung ke ujung di Rust dan hasilnya cocok dengan ERPNext Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| TRX-11-001 | dikerjakan | Golden test taxes_and_totals dan pricing: skenario diskon, pajak inklusif, multi-mata uang, pembulatan | L | 2 | `erp_transactions` | TRX-04-007, TRX-04-001, TRX-04-005, TRX-04-023 | Golden test taxes_and_totals (diskon, pajak inklusif, multi mata uang, pembulatan) ada; pricing menunggu TRX-04-023. 23 Des 2026 (sesi trx-engine): Bagian pr... |
