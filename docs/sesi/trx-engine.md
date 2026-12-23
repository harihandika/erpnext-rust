# Sesi trx-engine: Mesin transaksi bersama

Cabang `claude/trx-engine-881cf6`, crate `crates/erp_transactions`. Status `data/tasks.json` belum diubah;
sesi utama yang memindahkannya.

**CI:** commit kode terakhir `4e1afd1` hijau (run 51342245665; format, Clippy, tes memori dan PostgreSQL).

## Ringkasan

Semua 40 tugas TRX sudah punya kode di `erp_transactions`. Usul status: 17 `selesai`, 23 `dikerjakan`. Yang tetap
`dikerjakan` umumnya karena bagian yang
butuh stock ledger, serial/batch bundle, atau controller milik crate modul belum ada (lihat tabel).

Golden test terhadap Python asli: jadwal pembayaran, `update_valuation_rate`, komisi dan kontribusi tim sales,
Pricing Rule per item (1800 kasus) dan tingkat transaksi (400 kasus, `tools/golden/pricing_transaction.py`), GL
persediaan (1200 kasus). Bagian lain hanya punya tes skenario yang ditulis dari kode Python, belum dibandingkan
otomatis.

## Per tugas

"Usul" adalah status yang disarankan untuk `data/tasks.json`.

| Tugas | Usul | Catatan |
|---|---|---|
| TRX-04-001 `accounts_controller.py` | dikerjakan | Kurs, jadwal pembayaran, validasi pihak/price list/tahun buku/pajak, `set_missing_values`, Pricing Rule, Shipping Rule dan uang muka (`accounts_endpoints`, `advances`). Belum: gain/loss, deferred, dimensi akuntansi, POS, teks alamat; `validate` belum memanggil `set_missing_values` dan hitung pajak sendiri. |
| TRX-04-002 `subcontracting_controller.py` | dikerjakan | Kebutuhan bahan dari BOM (termasuk phantom), validasi item/gudang, bahan di supplier (transfer dikurangi konsumsi), `consumed_qty` order, biaya tambahan, stok saat ini. Belum: Serial and Batch Bundle, rate konsumsi/valuasi, retur Subcontracting Receipt, backflush penerimaan, material Job Card, posting stok. |
| TRX-04-003 `buying_controller.py` | dikerjakan | `update_valuation_rate`, barang ditolak. Belum: transfer internal, aset, stok ledger, subkontrak. |
| TRX-04-004 `sales_and_purchase_return.py` | dikerjakan | `returns`: validasi retur, rate retur, dokumen retur. Belum: batas Product Bundle, Serial and Batch Bundle retur. |
| TRX-04-005 `stock_controller.py` | dikerjakan | Validasi item/gudang/status, GL persediaan perpetual (`stock_gl`). Belum: GL khusus per dokumen, repost, serial/batch, Quality Inspection, putaway, reservasi. |
| TRX-04-006 `selling_controller.py` | dikerjakan | Komisi, diskon, harga minimum, validasi customer/item. Belum: packed item, terbilang, gross profit, stok ledger, reservasi. |
| TRX-04-007, TRX-04-010 | dikerjakan | Sudah `dikerjakan` sebelum sesi ini. |
| TRX-04-008 `queries.py` | selesai | Ke-28 query (lihat TRX-09-005). |
| TRX-04-009 `subcontracting_inward_controller.py` | dikerjakan | Validasi Stock Entry per purpose, qty order, rate bahan customer. Belum: serial/batch, Stock Reservation Entry, baris bahan tambahan, pembaruan Manufacture dan item sekunder, status order. |
| TRX-04-011 `transaction_base.py` | dikerjakan | `transaction_base`. Belum: lampiran Terms, penghapusan Event, teks alamat/kontak. |
| TRX-04-012 `trends.py` | selesai | `trends::get_columns`/`get_data` (agregat di memori). |
| TRX-04-013 `item_variant.py` | selesai | `item_variant` (lihat TRX-09-004). |
| TRX-04-014 `budget_controller.py` | dikerjakan | `budget_controller`; belum dipanggil Buying dan posting GL. |
| TRX-04-015 `website_list_for_contact.py` | dikerjakan | Daftar portal, permission website, role, tautan Contact. Belum: daftar Web Form, indikator status. |
| TRX-04-016 `ledger_preview.py` | dikerjakan | `ledger_preview` (dry run). Endpoint menunggu fungsi posting crate modul; masking field belum ada. |
| TRX-04-017, 018, 020 | dikerjakan | `item_close` (belum: stok reserved, Bin, Blanket Order), `linked_company_permission`, `print_settings` (Rust belum merender Print Format). |
| TRX-04-019 `draft_links.py` | selesai | `get_existing_drafts`. |
| TRX-04-021 `mapper.py` | dikerjakan | `mapper::get_qty_already_mapped`; pemetaan dokumen umum ada di `frappe_core::mapper`. |
| TRX-04-022 `get_item_details.py` | dikerjakan | Belum: blanket order, POS Profile, serial/batch, barcode, rate pembelian terakhir, deferred, aset. |
| TRX-04-023 `pricing_rule.py` | dikerjakan | Termasuk kupon, aturan ber-`condition`, dan Promotional Scheme (`promotional_scheme`; penyimpanan Pricing Rule menunggu controller di Accounts). Belum: endpoint `apply_pricing_rule`/`remove_pricing_rules`, validasi DocType Pricing Rule. |
| TRX-06-001 (retur) | selesai | `returns::make_return_doc`. |
| TRX-06-002, TRX-06-003 | dikerjakan | `make_rm_stock_entry`, `get_materials_from_supplier` (tanpa Serial and Batch Bundle). |
| TRX-08-001 | selesai | Job `update_invoice_status`. |
| TRX-09-001 endpoint `accounts_controller.py` | selesai | `apply_shipping_rule`, `set_advances`, `get_missing_company_details`, `update_company_master_and_address`. Method dokumen hanya terdaftar bila CRUD DocType-nya dilayani Rust. |
| TRX-09-002, 005, 006, 011, 012 | selesai | `api` dan `queries`. |
| TRX-09-003 `update_closed_status` | selesai | `item_close`; didaftarkan bila CRUD Sales Order dan Purchase Order dilayani Rust. |
| TRX-09-004 endpoint `item_variant.py` | selesai | `item_variant`; didaftarkan bila Rust melayani CRUD Item. |
| TRX-09-007 `process_item_selection` | selesai | `transaction_base`. |
| TRX-09-008 endpoint `stock_controller.py` | dikerjakan | `check_item_quality_inspection`. Belum: `make_quality_inspections` dan endpoint preview ledger. |
| TRX-09-009 endpoint `subcontracting_controller.py` | selesai | `make_rm_stock_entry`, `get_materials_from_supplier`, `get_current_stock`. |
| TRX-09-010 endpoint `subcontracting_inward_controller.py` | selesai | `get_fg_reference_names`. |
| TRX-11-001 golden pajak dan pricing | dikerjakan | Bagian pricing sudah ada; bagian pajak tidak berubah. |

## Perlu dikerjakan di luar crate ini

- `erpnext_server::registry()` sekarang memuat metadata DocType modul (tanpa controller, jadi CRUD tetap di
  Python) dan memanggil `erp_transactions::register`, sehingga endpoint dan link search mesin transaksi dilayani
  Rust.
- CRM: `erp_crm::register` masih mengosongkan `autoname` CRM Note dan Prospect Opportunity. Inti sekarang
  mendukung `autoincrement`, jadi pengosongan itu sebaiknya dihapus (dengan kolom bigint di site asli, nama hash
  gagal disimpan).
- Accounts, Quality, CRM: method dokumen bisa didaftarkan dengan `Registry::doc_method` supaya dipanggil lewat
  `run_doc_method` seperti dari form Python.
- Accounts: panggil `budget_controller::validate_gl_map` di `make_gl_entries`, dan sediakan controller Pricing Rule
  agar `promotional_scheme::on_update` bisa menyimpan aturan.
- Buying: panggil `budget_controller::validate_document` saat submit Purchase Order dan Material Request.
- Modul pemilik posting: daftarkan endpoint `show_*_ledger_preview` dengan `ledger_preview`.
- Modul laporan tren: panggil `trends::get_columns` lalu `get_data`.
- Stock/Subcontracting: panggil `subcontracting_controller` dan `subcontracting_inward_controller` dari hook dokumen.
- Crate modul (Selling, Buying, Stock, Accounts) belum memanggil controller di crate ini. Dokumen diubah ke
  `serde_json::Value`, lalu panggil `validate` atau fungsi satuannya dari hook controller.
- `update_valuation_rate`, komisi, dan `get_item_details` membaca DocType milik modul lain (Buying Settings,
  Selling Settings, Sales Team, Product Bundle, BOM). Tesnya memakai DocType uji kecil, jadi perlu diulang
  dengan DocType asli saat modul menyambungkannya.

## Tambahan di `frappe_core`

- `dates` (baru): `getdate`, `add_days`, `add_months`, awal/akhir bulan, `date_diff`, `formatdate`.
- `float::py_repr`: teks float persis seperti Python.
- `Ctx::rollback_only` (dry run, dipakai pratinjau ledger), `users::add_roles`, `invalid_email` publik,
  `document::to_row`/`from_row` publik.
- `Registry::doc_method` + `run_doc_method` (`method::DocMethod`); `frappe_http` mengembalikan `docs` dan
  meneruskan method dokumen yang belum diport ke Python.
- `Ctx::msgprint` / `msgprint_with`, dikirim sebagai `_server_messages`.
- `autoname = autoincrement` (sequence `{doctype}_id_seq`), juga untuk baris anak.
- DocType Communication, Communication Link, Email Template, Email Queue, Email Unsubscribe, Contact Us Settings.
- `safe_eval` (ekspresi gaya Python) dan `template` (Jinja sederhana) untuk kondisi SLA, Contract Template, dsb.

## Perbedaan yang diketahui dari Python

- `get_link_to_form` diganti nama DocType di pesan error (dan nama Pricing Rule tanpa tautan di peringatan).
- Peringatan Pricing Rule tingkat transaksi belum diteruskan `validate` ke `msgprint`.
- Daftar item pada pesan "not marked as sales item" mengikuti urutan baris, bukan urutan `get_all`.
- `get_period_date_ranges` dengan `year_start_date` (tanpa tahun buku) ditolak; di Python jalur itu gagal
  `UnboundLocalError`.
- Pesan commit `d64813b` memberi label Promotional Scheme sebagai TRX-04-021; tugas itu `mapper.py`, Promotional
  Scheme bagian TRX-04-023.
