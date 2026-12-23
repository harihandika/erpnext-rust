# Sesi trx-engine: Mesin transaksi bersama

Cabang `claude/trx-engine-881cf6`, crate `crates/erp_transactions`. Status `data/tasks.json` belum diubah;
sesi utama yang memindahkannya.

**CI terhenti (2026-12-23):** run untuk `4c0aa0b` tidak dijalankan GitHub ("recent account payments have failed
or your spending limit needs to be increased"). Perlu diperbaiki di Billing & plans akun GitHub sebelum ada kode
yang bisa diverifikasi (tes lokal tidak bisa dipakai di mesin ini).

- **Commit hijau terakhir:** `19c889c` (gabungan `origin/main`, run 51285210784; memori dan PostgreSQL).
- **Belum diverifikasi CI** (semua commit kode sesudah `19c889c`):

| Commit | Isi | Hasil CI |
|---|---|---|
| `d50fede` | `run_doc_method`, `msgprint`, `autoincrement`, DocType email, pendaftaran di server | PostgreSQL gagal (`_user_tags` ganda); tes memori lolos |
| `9d9d1fa` | `safe_eval`, template Jinja, perbaikan `_user_tags` | Clippy gagal, tes tidak jalan |
| `281313c` | Pricing Rule ber-condition | Tidak dijalankan sendiri |
| `fd8918f` | Perbaikan Clippy (memuat `281313c`) | Format, Clippy, memori lolos; PostgreSQL gagal satu tes (update baris bernama bigint) |
| `7ca3c12` | Tutup baris item, permission company, template cetak, peta qty | Belum pernah jalan |
| `4c0aa0b` | Perbaikan update bigint di PostgreSQL | Belum pernah jalan |

Saat CI hidup lagi: jalankan ulang run commit terakhir (run untuk `4c0aa0b` adalah 51291039934; commit sesudahnya
hanya dokumen, jadi run terbaru cabang ini memuat semua kode di atas) dan perbaiki kegagalan sebelum menambah kode.
Tugas yang bergantung pada commit di tabel tidak ditandai `selesai`.

## Ringkasan

8 tugas `selesai`, 15 `dikerjakan`, 17 `belum`. Yang diport adalah bagian dasar controller bersama. Selling,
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
| TRX-09-003 `update_closed_status` | dikerjakan | Endpoint ada di `item_close`, hanya didaftarkan bila CRUD Sales Order dan Purchase Order dilayani Rust. Belum diverifikasi CI. |
| TRX-09-004 endpoint `item_variant.py` | belum | Butuh pembuatan Item varian (`copy_attributes_to_variant`); `get_variant` sebagian saja akan merusak jalur manufacturer. |
| TRX-09-007 `process_item_selection` | belum | Method dokumen, butuh controller Selling. |
| TRX-09-009, TRX-09-010 | belum | Milik crate `erp_subcontracting`. |
| TRX-11-001 golden pajak dan pricing | dikerjakan | Bagian pricing: golden Pricing Rule (`tools/golden/pricing_rule.py`). Bagian pajak tidak berubah. |
| TRX-04-023 `pricing_rule.py` | dikerjakan | Ada: cari, saring, dan terapkan Pricing Rule per item (diskon, rate, margin, barang gratis), dipakai `get_item_details`; aturan tingkat transaksi (`pricing_transaction`: diskon dokumen, barang gratis, dipanggil `validate`); validasi dan hitungan pemakaian kupon. Belum: Promotional Scheme, endpoint `apply_pricing_rule`/`remove_pricing_rules` (butuh `validate_pricing_context`), validasi DocType Pricing Rule. Fungsi kupon belum dipanggil hook submit/cancel (controller invoice ada di crate modul). Aturan ber-`condition` dievaluasi dengan `safe_eval` (yang gagal dievaluasi dilewati, seperti Python). |
| TRX-04-008 `queries.py` | selesai | Ke-28 query sudah diport (lihat TRX-09-005). |
| TRX-04-019 `draft_links.py` | selesai | `get_existing_drafts` (lihat TRX-09-002). |
| TRX-04-017 `item_close.py` | dikerjakan | `item_close`. Belum: validasi stok reserved dan subkontrak, qty Bin, Blanket Order; persen tagihan dari `billed_amt`/`amount`. Belum diverifikasi CI. |
| TRX-04-018 `linked_company_permission.py` | dikerjakan | `linked_company_permission` (hook permission dan list). Belum diverifikasi CI. |
| TRX-04-020 `print_settings.py` | dikerjakan | `print_settings` (peta template; Rust belum merender Print Format). Belum diverifikasi CI. |
| TRX-04-021 `mapper.py` | dikerjakan | `mapper::get_qty_already_mapped`. Belum diverifikasi CI. |
| TRX-04-002, 004, 009, 011 s.d. 016 | belum | |
| TRX-06-001 s.d. TRX-06-003 (pemetaan) | belum | |

## Perlu dikerjakan di luar crate ini

- `erpnext_server::registry()` sekarang memuat metadata DocType modul (tanpa controller, jadi CRUD tetap di
  Python) dan memanggil `erp_transactions::register`, sehingga endpoint dan link search mesin transaksi dilayani
  Rust.
- CRM: `erp_crm::register` masih mengosongkan `autoname` CRM Note dan Prospect Opportunity. Inti sekarang
  mendukung `autoincrement`, jadi pengosongan itu sebaiknya dihapus (dengan kolom bigint di site asli, nama hash
  gagal disimpan).
- Accounts, Quality, CRM: method dokumen bisa didaftarkan dengan `Registry::doc_method` supaya dipanggil lewat
  `run_doc_method` seperti dari form Python.
- Crate modul (Selling, Buying, Stock, Accounts) belum memanggil controller di crate ini. Dokumen diubah ke
  `serde_json::Value`, lalu panggil `validate` atau fungsi satuannya dari hook controller.
- `update_valuation_rate`, komisi, dan `get_item_details` membaca DocType milik modul lain (Buying Settings,
  Selling Settings, Sales Team, Product Bundle, BOM). Tesnya memakai DocType uji kecil, jadi perlu diulang
  dengan DocType asli saat modul menyambungkannya.

## Tambahan di `frappe_core`

- `dates` (baru): `getdate`, `add_days`, `add_months`, awal/akhir bulan, `date_diff`, `formatdate`.
- `float::py_repr`: teks float persis seperti Python.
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
