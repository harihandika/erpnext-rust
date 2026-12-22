# 01. Mesin transaksi bersama (`erpnext/controllers`)

Folder `erpnext/controllers` bukan modul, tapi berisi logika yang dipakai hampir semua dokumen transaksi. Ukurannya sekitar 21 ribu baris Python (ditambah 10,7 ribu baris tes). Di Rust, bagian ini menjadi crate `erp_transactions`.

## Hierarki kelas di Python

```
frappe Document
└── StatusUpdater            controllers/status_updater.py
    └── TransactionBase      utilities/transaction_base.py
        └── AccountsController       controllers/accounts_controller.py
            └── StockController      controllers/stock_controller.py
                ├── SellingController         -> Quotation, Sales Order, Delivery Note, Sales Invoice, POS Invoice
                └── SubcontractingController
                    └── BuyingController      -> Supplier Quotation, Purchase Order, Purchase Receipt, Purchase Invoice
```

Rust tidak punya pewarisan kelas, jadi rantai ini perlu dipecah menjadi **komposisi**: struct dokumen menyimpan bagian-bagian bersama (header pihak, baris item, pajak, total), dan fungsi bersama bekerja pada trait (`HasItems`, `HasTaxes`, `HasParty`, `PostsStock`, `PostsGl`).

## Isi folder

| File | Baris | Tanggung jawab |
|---|---|---|
| `subcontracting_controller.py` | 1.943 | Bahan yang dikirim ke dan diterima dari subkontraktor; dipakai juga oleh Buying |
| `buying_controller.py` | 1.901 | Validasi pembelian, biaya landed, valuasi item masuk, aset dari pembelian |
| `accounts_controller.py` | 1.859 | Mata uang dan kurs, pihak (customer/supplier), jadwal pembayaran, uang muka, validasi akun, pembulatan |
| `sales_and_purchase_return.py` | 1.678 | Retur penjualan/pembelian, credit/debit note |
| `stock_controller.py` | 1.496 | Posting Stock Ledger Entry, GL perpetual inventory, serial/batch, Quality Inspection |
| `selling_controller.py` | 1.425 | Validasi penjualan, harga jual di bawah valuasi, komisi Sales Team |
| `taxes_and_totals.py` | 1.368 | Hitung jumlah per baris, diskon, pajak berantai, pembulatan, grand total |
| `subcontracting_inward_controller.py` | 1.328 | Subkontrak masuk (bahan dari pelanggan) |
| `queries.py` | 1.302 | Query pencarian untuk field Link (item, customer, batch, akun, dll.) |
| `status_updater.py` | 934 | Memperbarui `per_billed`, `per_delivered`, `per_received` dan status di dokumen sumber |
| `trends.py` | 564 | Dasar laporan tren penjualan/pembelian |
| `item_variant.py` | 494 | Pembuatan varian item dari atribut |
| `budget_controller.py` | 429 | Pengecekan budget saat transaksi |
| `website_list_for_contact.py` | 334 | Daftar dokumen di portal untuk kontak |
| `ledger_preview.py` | 186 | Pratinjau GL/SLE sebelum submit |

## Logika yang terduplikasi di JavaScript

`erpnext/public/js/controllers/taxes_and_totals.js` (1.264 baris) dan `transaction.js` (3.305 baris) menghitung ulang total dan pajak di browser agar form langsung ter-update. Python dan JS harus selalu memberi hasil yang sama.

Di Rust ini bisa disatukan: satu implementasi `taxes_and_totals` di `erp_transactions`, dipakai di server dan dikompilasi ke WebAssembly untuk frontend, atau diekspos sebagai endpoint "hitung ulang" yang dipanggil form.

## Fungsi lintas modul lain yang ikut masuk ke `erp_transactions`

- `stock/get_item_details.py` (1.808 baris): default item, harga, UOM, gudang, pajak per baris.
- `accounts/doctype/pricing_rule/utils.py` (768 baris): Pricing Rule dan Promotional Scheme.
- `accounts/party.py` (1.030 baris): default pihak, termin, akun piutang/hutang. Ini masuk ke crate `erp_party` bersama master Customer dan Supplier, satu lapis di bawah `erp_transactions`.
- Pemetaan dokumen (`get_mapped_doc`, fungsi `make_*`): Quotation -> Sales Order -> Delivery Note -> Sales Invoice, dan seterusnya.

## Catatan desain

- `status_updater` memperbarui dokumen sumber di modul lain. Agar crate Rust tidak saling bergantung melingkar, konfigurasikan relasinya sebagai data (DocType sumber, field target, field jumlah), seperti `status_updater` di Python yang juga berbasis konfigurasi.
- Semua perhitungan uang memakai decimal dengan presisi per field. Port aturan `flt()` dan `precision` Frappe lebih dulu, lalu uji `taxes_and_totals` dengan tes Python sebagai acuan.
