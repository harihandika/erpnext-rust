# Sesi trx-engine: Mesin transaksi bersama

Cabang `claude/trx-engine-881cf6`, crate `crates/erp_transactions`. Status `data/tasks.json` belum diubah;
sesi utama yang memindahkannya.

SHA lolos CI: `ad7f017` (memori dan PostgreSQL). Commit sesudahnya hanya menambah file ini.

## Ringkasan

1 tugas `selesai`, 8 `dikerjakan`, 31 `belum`. Yang diport adalah bagian dasar controller bersama. Selling,
Buying, Manufacturing, dan Subcontracting sudah bisa memakai fungsi di bawah, tetapi controller-controller ini
belum lengkap.

Golden test terhadap Python asli: jadwal pembayaran, `update_valuation_rate`, komisi dan kontribusi tim sales.
Bagian lain (kurs, pihak, `get_item_details`, stock controller, batas diskon dan harga jual) hanya punya tes
skenario yang ditulis dari kode Python, belum dibandingkan otomatis.

## Per tugas

| Tugas | Status | Catatan |
|---|---|---|
| TRX-04-001 `accounts_controller.py` | dikerjakan | Ada: mata uang dan kurs price list, `get_exchange_rate`, jadwal pembayaran dan jatuh tempo (golden 600 kasus), validasi pihak, price list aktif, supplier ditahan, tahun buku, qty nol, total negatif. Belum: uang muka, gain/loss, deferred, Pricing Rule, Shipping Rule, dimensi akuntansi, retur, `Party Specific Item`. |
| TRX-04-003 `buying_controller.py` | dikerjakan | Ada: `update_valuation_rate` dan aturan barang ditolak (golden 500 kasus). Belum: transfer internal, retur barang ditolak, serial/batch, aset, stok ledger, subkontrak, set_missing_values. |
| TRX-04-005 `stock_controller.py` | dikerjakan | Ada: item harus ada, faktor konversi, rate per satuan stok, item dari customer, peringatan rate nol, validasi gudang, status Closed/On Hold, pasangan item-gudang. Belum: GL persediaan, serial/batch bundle, Quality Inspection, putaway, reservasi stok, repost, billing percentage. |
| TRX-04-006 `selling_controller.py` | dikerjakan | Ada: komisi dan kontribusi tim sales (golden 400 kasus), batas diskon, harga jual minimum, item ganda, gudang customer, customer diblokir, tanda item jual, qty satuan stok. Belum: packed item, set_missing_values, terbilang, gross profit, stok ledger, reservasi, pick list, `validate_item_uoms`. |
| TRX-04-007 `taxes_and_totals.py` | dikerjakan | Sudah `dikerjakan` sebelum sesi ini; tidak disentuh. |
| TRX-04-010 `status_updater.py` | dikerjakan | Sudah `dikerjakan` sebelum sesi ini; tidak disentuh. |
| TRX-04-022 `get_item_details.py` | dikerjakan | Ada: default item/grup/brand, akun, cost center, gudang, UOM, template pajak item dan `item_tax_rate`, kode item pihak, harga Price List, Bin, valuasi, lead time. Belum: Pricing Rule, blanket order, POS Profile, serial/batch, barcode, harga terkunci dari sumber, rate pembelian terakhir, deferred, aset tetap, `insert_item_price`, cek izin pemanggil. |
| TRX-08-001 job `update_invoice_status` | selesai | Terdaftar lewat `erp_transactions::register`, diuji (termasuk diulang). Log job ditulis scheduler `frappe_core`. |
| TRX-09-001 s.d. TRX-09-012 (endpoint API) | belum | |
| TRX-11-001 golden pajak dan pricing | dikerjakan | Tidak berubah; bagian pricing menunggu TRX-04-023. |
| TRX-04-002, 004, 008, 009, 011 s.d. 021, 023 | belum | |
| TRX-06-001 s.d. TRX-06-003 (pemetaan) | belum | |

## Perlu dikerjakan di luar crate ini

- `erpnext_server::registry()` baru mendaftarkan Quality. `erp_transactions::register` perlu dipanggil di sana
  (setelah DocType modul transaksi) agar job harian berjalan di server.
- Crate modul (Selling, Buying, Stock, Accounts) belum memanggil controller di crate ini. Dokumen diubah ke
  `serde_json::Value`, lalu panggil `validate` atau fungsi satuannya dari hook controller.
- `update_valuation_rate`, komisi, dan `get_item_details` membaca DocType milik modul lain (Buying Settings,
  Selling Settings, Sales Team, Product Bundle, BOM). Tesnya memakai DocType uji kecil, jadi perlu diulang
  dengan DocType asli saat modul menyambungkannya.

## Tambahan di `frappe_core`

- `dates` (baru): `getdate`, `add_days`, `add_months`, awal/akhir bulan, `date_diff`, `formatdate`.
- `float::py_repr`: teks float persis seperti Python.

## Perbedaan yang diketahui dari Python

- `get_link_to_form` diganti nama DocType di pesan error.
- Daftar item pada pesan "not marked as sales item" mengikuti urutan baris, bukan urutan `get_all`.
