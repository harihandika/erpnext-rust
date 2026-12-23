# Sesi trx-engine: Mesin transaksi bersama

Cabang `claude/trx-engine-881cf6`, crate `crates/erp_transactions`. Status `data/tasks.json` belum diubah;
sesi utama yang memindahkannya.

SHA lolos CI: `cf0bfb6` (memori dan PostgreSQL). Commit sesudahnya hanya menambah file ini.

## Ringkasan

6 tugas `selesai`, 10 `dikerjakan`, 24 `belum`. Yang diport adalah bagian dasar controller bersama. Selling,
Buying, Manufacturing, dan Subcontracting sudah bisa memakai fungsi di bawah, tetapi controller-controller ini
belum lengkap.

Golden test terhadap Python asli: jadwal pembayaran, `update_valuation_rate`, komisi dan kontribusi tim sales,
Pricing Rule per item (1800 kasus) dan tingkat transaksi (400 kasus, `tools/golden/pricing_transaction.py`), GL
persediaan (1200 kasus). Bagian lain (kurs, pihak, `get_item_details`, `set_missing_values`, validasi stock
controller, batas diskon dan harga jual, endpoint dan query pencarian) hanya punya tes skenario yang ditulis dari
kode Python, belum dibandingkan otomatis.

## Per tugas

| Tugas | Status | Catatan |
|---|---|---|
| TRX-04-001 `accounts_controller.py` | dikerjakan | Ada: mata uang dan kurs price list, `get_exchange_rate`, jadwal pembayaran dan jatuh tempo (golden 600 kasus), validasi pihak, price list aktif, supplier ditahan, tahun buku, qty nol, total negatif, template pajak aktif, akun pajak per company, `set_missing_values` (`set_missing`: default pihak, akun piutang/hutang, Tax Rule, termin, jatuh tempo, nilai baris, pajak template) untuk invoice dan order, serta Pricing Rule tingkat transaksi di `validate`. Belum: uang muka, gain/loss, deferred, Shipping Rule, dimensi akuntansi, retur, `Party Specific Item`, POS, teks alamat; `validate` belum memanggil `set_missing_values` dan hitung pajak sendiri. |
| TRX-04-003 `buying_controller.py` | dikerjakan | Ada: `update_valuation_rate` dan aturan barang ditolak (golden 500 kasus). Belum: transfer internal, retur barang ditolak, serial/batch, aset, stok ledger, subkontrak, set_missing_values. |
| TRX-04-005 `stock_controller.py` | dikerjakan | Ada: item harus ada, faktor konversi, rate per satuan stok, item dari customer, peringatan rate nol, validasi gudang, status Closed/On Hold, pasangan item-gudang, GL persediaan perpetual (`stock_gl`: `get_gl_entries`/`make_gl_entries`, posting dan pembalikan). Belum: entri GL khusus Purchase Receipt/Delivery Note/Stock Entry (landed cost, pajak valuasi, akuntansi provisional), mode repost, serial/batch bundle, Quality Inspection, putaway, reservasi stok, billing percentage. |
| TRX-04-006 `selling_controller.py` | dikerjakan | Ada: komisi dan kontribusi tim sales (golden 400 kasus), batas diskon, harga jual minimum, item ganda, gudang customer, customer diblokir, tanda item jual, qty satuan stok. Belum: packed item, set_missing_values, terbilang, gross profit, stok ledger, reservasi, pick list, `validate_item_uoms`. |
| TRX-04-007 `taxes_and_totals.py` | dikerjakan | Sudah `dikerjakan` sebelum sesi ini; tidak disentuh. |
| TRX-04-010 `status_updater.py` | dikerjakan | Sudah `dikerjakan` sebelum sesi ini; tidak disentuh. |
| TRX-04-022 `get_item_details.py` | dikerjakan | Ada: default item/grup/brand, akun, cost center, gudang, UOM, template pajak item dan `item_tax_rate`, kode item pihak, harga Price List, Bin, valuasi, lead time, Pricing Rule. Belum: blanket order, POS Profile, serial/batch, barcode, harga terkunci dari sumber, rate pembelian terakhir, deferred, aset tetap, `insert_item_price`, cek izin pemanggil. |
| TRX-08-001 job `update_invoice_status` | selesai | Terdaftar lewat `erp_transactions::register`, diuji (termasuk diulang). Log job ditulis scheduler `frappe_core`. |
| TRX-09-011 endpoint `taxes_and_totals.py` | selesai | `get_round_off_applicable_accounts`, `get_rounding_tax_settings` di `api`; kontrak di dokumentasi modul, butuh login, diuji lewat `method::execute`. Belum dilayani `erpnext_server` (lihat di bawah). |
| TRX-09-012 endpoint `trends.py` | selesai | `get_period_date_ranges`, sama seperti di atas. |
| TRX-09-002 endpoint `draft_links.py` | selesai | `get_existing_drafts` di `api`, izin dicek. |
| TRX-09-005 endpoint `queries.py` | selesai | Ke-28 query di `queries`, terdaftar sebagai search query field Link dan fungsi whitelist; semuanya diuji. Urutan dan halaman dikerjakan di memori (urutan byte, bukan collation database), dan `item_query` tanpa indeks pencarian. |
| TRX-09-006 endpoint `sales_and_purchase_return.py` | selesai | `get_payment_data`, `get_invoice_item_returned_qty`, `is_invoice_returnable`. |
| TRX-09-008 endpoint `stock_controller.py` | dikerjakan | Ada: `check_item_quality_inspection`. Belum: `make_quality_inspections` (membuat dokumen) dan tiga preview ledger (butuh format laporan). |
| TRX-09-001 endpoint `accounts_controller.py` | belum | Butuh `run_doc_method`, render alamat, dan `set_advances` yang belum ada. |
| TRX-09-003 `update_closed_status` | belum | Butuh hook controller milik crate modul. |
| TRX-09-004 endpoint `item_variant.py` | belum | Butuh pembuatan Item varian (`copy_attributes_to_variant`); `get_variant` sebagian saja akan merusak jalur manufacturer. |
| TRX-09-007 `process_item_selection` | belum | Method dokumen, butuh controller Selling. |
| TRX-09-009, TRX-09-010 | belum | Milik crate `erp_subcontracting`. |
| TRX-11-001 golden pajak dan pricing | dikerjakan | Bagian pricing: golden Pricing Rule (`tools/golden/pricing_rule.py`). Bagian pajak tidak berubah. |
| TRX-04-023 `pricing_rule.py` | dikerjakan | Ada: cari, saring, dan terapkan Pricing Rule per item (diskon, rate, margin, barang gratis), dipakai `get_item_details`; aturan tingkat transaksi (`pricing_transaction`: diskon dokumen, barang gratis, dipanggil `validate`); validasi dan hitungan pemakaian kupon. Belum: Promotional Scheme, endpoint `apply_pricing_rule`/`remove_pricing_rules` (butuh `validate_pricing_context`), validasi DocType Pricing Rule. Fungsi kupon belum dipanggil hook submit/cancel (controller invoice ada di crate modul). Aturan ber-`condition` ditolak dengan error (belum ada `safe_eval`). |
| TRX-04-002, 004, 008, 009, 011 s.d. 021 | belum | |
| TRX-06-001 s.d. TRX-06-003 (pemetaan) | belum | |

## Perlu dikerjakan di luar crate ini

- `erpnext_server::registry()` baru mendaftarkan Quality, dan sesi ini sengaja tidak menambah
  `erp_transactions::register` di sana: job harian dan endpoint hanya didaftarkan bila DocType yang dibacanya ada
  di registri (supaya tidak diambil alih dari Python sebelum Rust bisa melayaninya), jadi sekarang pemanggilan itu
  tidak mendaftarkan apa pun. Panggil setelah modul Setup, Accounts, dan invoice didaftarkan di server.
- Crate modul (Selling, Buying, Stock, Accounts) belum memanggil controller di crate ini. Dokumen diubah ke
  `serde_json::Value`, lalu panggil `validate` atau fungsi satuannya dari hook controller.
- `update_valuation_rate`, komisi, dan `get_item_details` membaca DocType milik modul lain (Buying Settings,
  Selling Settings, Sales Team, Product Bundle, BOM). Tesnya memakai DocType uji kecil, jadi perlu diulang
  dengan DocType asli saat modul menyambungkannya.

## Tambahan di `frappe_core`

- `dates` (baru): `getdate`, `add_days`, `add_months`, awal/akhir bulan, `date_diff`, `formatdate`.
- `float::py_repr`: teks float persis seperti Python.

## Perbedaan yang diketahui dari Python

- `get_link_to_form` diganti nama DocType di pesan error (dan nama Pricing Rule tanpa tautan di peringatan).
- Peringatan Pricing Rule tingkat transaksi tidak sampai ke pengguna lewat `validate` (belum ada `msgprint`).
- Daftar item pada pesan "not marked as sales item" mengikuti urutan baris, bukan urutan `get_all`.
- `get_period_date_ranges` dengan `year_start_date` (tanpa tahun buku) ditolak; di Python jalur itu gagal
  `UnboundLocalError`.
