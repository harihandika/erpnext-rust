# 01. Mesin transaksi bersama (`erp_transactions`)

Port `erpnext/controllers` dan fungsi transaksi lintas modul. Latar belakang ada di [../01-mesin-transaksi-bersama.md](../01-mesin-transaksi-bersama.md).

**Jumlah tugas:** 40  
**Selesai:** 17 tugas, 57 dari 275 poin  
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
| TRX-04-001 | dikerjakan | Port `accounts_controller.py`: AccountsController: mata uang, kurs, pihak, jadwal pembayaran, uang muka, pembulatan | XL | 2 | `erp_transactions` | FRM-04-002, FRM-02-005 | 24 Des 2026 (sesi trx-engine): Kurs, jadwal pembayaran, validasi pihak/price list/tahun buku/pajak, `set_missing_values`, Pricing Rule, Shipping Rule dan uan... |
| TRX-04-002 | dikerjakan | Port `subcontracting_controller.py`: SubcontractingController: bahan dikirim/diterima subkontraktor | XL | 4 | `erp_subcontracting` | FRM-04-002, FRM-02-005 | 24 Des 2026 (sesi trx-engine): Kebutuhan bahan dari BOM (termasuk phantom), validasi item/gudang, bahan di supplier (transfer dikurangi konsumsi), `consumed_... |
| TRX-04-003 | dikerjakan | Port `buying_controller.py`: BuyingController: validasi pembelian, landed cost, valuasi item masuk, aset dari pembelian | XL | 2 | `erp_transactions` | FRM-04-002, FRM-02-005, TRX-04-005 | 24 Des 2026 (sesi trx-engine): update_valuation_rate`, barang ditolak. Belum: transfer internal, aset, stok ledger, subkontrak. |
| TRX-04-004 | dikerjakan | Port `sales_and_purchase_return.py`: Retur penjualan/pembelian, credit/debit note | XL | 2 | `erp_transactions` | FRM-04-002, FRM-02-005 | 24 Des 2026 (sesi trx-engine): returns`: validasi retur, rate retur, dokumen retur. Belum: batas Product Bundle, Serial and Batch Bundle retur. |
| TRX-04-005 | dikerjakan | Port `stock_controller.py`: StockController: posting SLE, GL perpetual inventory, serial/batch, Quality Inspection | XL | 2 | `erp_transactions` | FRM-04-002, FRM-02-005 | 24 Des 2026 (sesi trx-engine): Validasi item/gudang/status, GL persediaan perpetual (`stock_gl`). Belum: GL khusus per dokumen, repost, serial/batch, Quality... |
| TRX-04-006 | dikerjakan | Port `selling_controller.py`: SellingController: validasi penjualan, harga di bawah valuasi, Sales Team | XL | 2 | `erp_transactions` | FRM-04-002, FRM-02-005, TRX-04-005 | 24 Des 2026 (sesi trx-engine): Komisi, diskon, harga minimum, validasi customer/item. Belum: packed item, terbilang, gross profit, stok ledger, reservasi. |
| TRX-04-007 | dikerjakan | Port `taxes_and_totals.py`: Hitung baris, diskon, pajak berantai, pembulatan, grand total (juga dipakai frontend) | XL | 2 | `erp_transactions` | FRM-04-002, FRM-02-005 | erp_transactions::taxes_and_totals: port calculate_taxes_and_totals (baris, margin/diskon, pajak berantai dan inklusif, diskon tambahan, pembulatan, grand to... |
| TRX-04-008 | selesai | Port `queries.py`: Query pencarian Link field (item, customer, batch, akun, dll.) | XL | 2 | `erp_transactions` | FRM-04-002, FRM-02-005 | 24 Des 2026 (sesi trx-engine): Ke-28 query (lihat TRX-09-005). |
| TRX-04-009 | dikerjakan | Port `subcontracting_inward_controller.py`: Subkontrak masuk (bahan dari pelanggan) | L | 4 | `erp_subcontracting` | FRM-04-002, FRM-02-005 | 24 Des 2026 (sesi trx-engine): Validasi Stock Entry per purpose, qty order, rate bahan customer. Belum: serial/batch, Stock Reservation Entry, baris bahan ta... |
| TRX-04-010 | dikerjakan | Port `status_updater.py`: StatusUpdater berbasis konfigurasi: per_billed, per_delivered, per_received | L | 2 | `erp_transactions` | FRM-04-002, FRM-02-005 | erp_transactions::status_updater: status_map 14 DocType (cocok 2100 kasus terhadap kondisi Python asli), get_status/set_status, update_qty (dua sumber, cance... |
| TRX-04-011 | dikerjakan | Port `transaction_base.py`: TransactionBase: validasi UOM, tanggal, dan dasar semua transaksi | L | 2 | `erp_transactions` | FRM-04-002, FRM-02-005 | 24 Des 2026 (sesi trx-engine): transaction_base`. Belum: lampiran Terms, penghapusan Event, teks alamat/kontak. |
| TRX-04-012 | selesai | Port `trends.py`: logika transaksi bersama | L | 2 | `erp_transactions` | FRM-04-002, FRM-02-005 | 24 Des 2026 (sesi trx-engine): trends::get_columns`/`get_data` (agregat di memori). |
| TRX-04-013 | selesai | Port `item_variant.py`: logika transaksi bersama | L | 2 | `erp_transactions` | FRM-04-002, FRM-02-005 | 24 Des 2026 (sesi trx-engine): item_variant` (lihat TRX-09-004). |
| TRX-04-014 | dikerjakan | Port `budget_controller.py`: logika transaksi bersama | M | 2 | `erp_transactions` | FRM-04-002, FRM-02-005 | 24 Des 2026 (sesi trx-engine): budget_controller`. 24 Des 2026 (`8d88f49`, belum lulus CI): dipanggil saat submit Purchase Order. Belum dipanggil Material Re... |
| TRX-04-015 | dikerjakan | Port `website_list_for_contact.py`: logika transaksi bersama | M | 2 | `erp_transactions` | FRM-04-002, FRM-02-005 | 24 Des 2026 (sesi trx-engine): Daftar portal, permission website, role, tautan Contact. Belum: daftar Web Form, indikator status. |
| TRX-04-016 | dikerjakan | Port `ledger_preview.py`: logika transaksi bersama | M | 2 | `erp_transactions` | FRM-04-002, FRM-02-005 | 24 Des 2026 (sesi trx-engine): ledger_preview` (dry run). Endpoint menunggu fungsi posting crate modul; masking field belum ada. |
| TRX-04-017 | dikerjakan | Port `item_close.py`: logika transaksi bersama | M | 2 | `erp_transactions` | FRM-04-002, FRM-02-005 | 24 Des 2026 (sesi trx-engine): item_close` (belum: stok reserved, Bin, Blanket Order), `linked_company_permission`, `print_settings` (Rust belum merender Pri... |
| TRX-04-018 | - | Port `linked_company_permission.py`: logika transaksi bersama | S | 2 | `erp_transactions` | FRM-04-002, FRM-02-005 | 110 baris Python |
| TRX-04-019 | selesai | Port `draft_links.py`: logika transaksi bersama | S | 2 | `erp_transactions` | FRM-04-002, FRM-02-005 | 24 Des 2026 (sesi trx-engine): get_existing_drafts`. |
| TRX-04-020 | - | Port `print_settings.py`: logika transaksi bersama | S | 2 | `erp_transactions` | FRM-04-002, FRM-02-005 | 54 baris Python |
| TRX-04-021 | dikerjakan | Port `mapper.py`: logika transaksi bersama | S | 2 | `erp_transactions` | FRM-04-002, FRM-02-005 | 24 Des 2026 (sesi trx-engine): mapper::get_qty_already_mapped`; pemetaan dokumen umum ada di `frappe_core::mapper`. |
| TRX-04-022 | dikerjakan | Port `get_item_details.py`: get_item_details: default item, harga, UOM, gudang, pajak per baris | XL | 2 | `erp_transactions` | TRX-04-001 | 24 Des 2026 (sesi trx-engine): Belum: blanket order, POS Profile, serial/batch, barcode, rate pembelian terakhir, deferred, aset. |
| TRX-04-023 | dikerjakan | Port `utils.py`: Pricing Rule dan Promotional Scheme | L | 2 | `erp_transactions` | TRX-04-001 | 24 Des 2026 (sesi trx-engine): Termasuk kupon, aturan ber-`condition`, dan Promotional Scheme (`promotional_scheme`; penyimpanan Pricing Rule menunggu contro... |

## TRX-06 Pemetaan antar dokumen

**Kriteria selesai:** Pemetaan berbasis metadata (dokumen generik), tanpa dependensi crate ke modul sumber; hasil sama dengan `get_mapped_doc` Python untuk data uji.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| TRX-06-001 | selesai | `make_return_doc` (sales_and_purchase_return.py) | S | 2 | `erp_transactions` | TRX-04-004 | 24 Des 2026 (sesi trx-engine): returns::make_return_doc`. |
| TRX-06-002 | dikerjakan | `make_rm_stock_entry` (subcontracting_controller.py) | S | 4 | `erp_subcontracting` | TRX-04-002 | 24 Des 2026 (sesi trx-engine): make_rm_stock_entry`, `get_materials_from_supplier` (tanpa Serial and Batch Bundle). |
| TRX-06-003 | dikerjakan | `make_return_stock_entry_for_subcontract` (subcontracting_controller.py) | S | 4 | `erp_subcontracting` | TRX-04-002 | 24 Des 2026 (sesi trx-engine): make_rm_stock_entry`, `get_materials_from_supplier` (tanpa Serial and Batch Bundle). |

## TRX-08 Job terjadwal dan event

**Kriteria selesai:** Terdaftar di scheduler/event bus `frappe_core`; idempoten bila diulang; dicatat di log job.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| TRX-08-001 | selesai | Job daily_maintenance: `erpnext.controllers.accounts_controller.update_invoice_status` | S | 2 | `erp_transactions` | FRM-07-002 | 24 Des 2026 (sesi trx-engine): Job `update_invoice_status`. |

## TRX-09 Endpoint API

**Kriteria selesai:** Kontrak request/response terdokumentasi; permission dicek; tes API lulus.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| TRX-09-001 | selesai | Endpoint API di `accounts_controller.py` (4) | S | 2 | `erp_transactions` | FRM-06-002 | 24 Des 2026 (sesi trx-engine): apply_shipping_rule`, `set_advances`, `get_missing_company_details`, `update_company_master_and_address`. Method dokumen hanya... |
| TRX-09-002 | selesai | Endpoint API di `draft_links.py` (1) | S | 2 | `erp_transactions` | FRM-06-002 | 24 Des 2026 (sesi trx-engine): api` dan `queries`. |
| TRX-09-003 | selesai | Endpoint API di `item_close.py` (1) | S | 2 | `erp_transactions` | FRM-06-002 | 24 Des 2026 (sesi trx-engine): item_close`; didaftarkan bila CRUD Sales Order dan Purchase Order dilayani Rust. |
| TRX-09-004 | selesai | Endpoint API di `item_variant.py` (4) | S | 2 | `erp_transactions` | FRM-06-002 | 24 Des 2026 (sesi trx-engine): item_variant`; didaftarkan bila Rust melayani CRUD Item. |
| TRX-09-005 | selesai | Endpoint API di `queries.py` (28) | L | 2 | `erp_transactions` | FRM-06-002 | 23 Des 2026 (sesi trx-engine): Ke-28 query di `queries`, terdaftar sebagai search query field Link dan fungsi whitelist; semuanya diuji. Urutan dan halaman d... |
| TRX-09-006 | selesai | Endpoint API di `sales_and_purchase_return.py` (3) | S | 2 | `erp_transactions` | FRM-06-002 | 23 Des 2026 (sesi trx-engine): `get_payment_data`, `get_invoice_item_returned_qty`, `is_invoice_returnable`. |
| TRX-09-007 | selesai | Endpoint API di `selling_controller.py` (1) | S | 2 | `erp_transactions` | FRM-06-002 | 24 Des 2026 (sesi trx-engine): transaction_base`. |
| TRX-09-008 | dikerjakan | Endpoint API di `stock_controller.py` (5) | S | 2 | `erp_transactions` | FRM-06-002 | 24 Des 2026 (sesi trx-engine): check_item_quality_inspection`. Belum: `make_quality_inspections` dan endpoint preview ledger. |
| TRX-09-009 | selesai | Endpoint API di `subcontracting_controller.py` (2) | S | 4 | `erp_subcontracting` | FRM-06-002 | 24 Des 2026 (sesi trx-engine): make_rm_stock_entry`, `get_materials_from_supplier`, `get_current_stock`. |
| TRX-09-010 | selesai | Endpoint API di `subcontracting_inward_controller.py` (1) | S | 4 | `erp_subcontracting` | FRM-06-002 | 24 Des 2026 (sesi trx-engine): get_fg_reference_names`. |
| TRX-09-011 | selesai | Endpoint API di `taxes_and_totals.py` (2) | S | 2 | `erp_transactions` | FRM-06-002 | 23 Des 2026 (sesi trx-engine): `get_round_off_applicable_accounts`, `get_rounding_tax_settings` di `api`; kontrak di dokumentasi modul, butuh login, diuji le... |
| TRX-09-012 | selesai | Endpoint API di `trends.py` (1) | S | 2 | `erp_transactions` | FRM-06-002 | 23 Des 2026 (sesi trx-engine): `get_period_date_ranges`, sama seperti di atas. |

## TRX-11 Uji integrasi dan penerimaan modul

**Kriteria selesai:** Alur bisnis utama modul berjalan ujung ke ujung di Rust dan hasilnya cocok dengan ERPNext Python.

| ID | Status | Tugas | Ukuran | Fase | Crate | Bergantung pada | Catatan |
|---|---|---|---|---|---|---|---|
| TRX-11-001 | dikerjakan | Golden test taxes_and_totals dan pricing: skenario diskon, pajak inklusif, multi-mata uang, pembulatan | L | 2 | `erp_transactions` | TRX-04-007, TRX-04-001, TRX-04-005, TRX-04-023 | Golden test taxes_and_totals (diskon, pajak inklusif, multi mata uang, pembulatan) ada; pricing menunggu TRX-04-023. 24 Des 2026 (sesi trx-engine): Bagian pr... |
