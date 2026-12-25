# Sesi bench-flow: uji banding alur beli-jual Rust vs Python (FRM-11-001)

Branch `bench-flow` (dari `order-controller` `68a2960`). File yang diubah: `tools/bench/flow.py` (baru),
`.github/workflows/bench.yml` (satu langkah baru), dan dokumen ini. Kode Rust, `status.json`, `HANDOVER.md`, dan
`data/*` tidak diubah.

Ini langkah 2 di "Langkah berikutnya" `docs/HANDOVER.md`: alur beli, terima, jual, kirim, tagih, dan bayar dijalankan
lewat server Rust di database ERPNext sungguhan, lalu GL, SLE, dan outstanding dibandingkan dengan hasil Python.

**Status:** skrip belum pernah dijalankan terhadap bench sungguhan (tidak ada bench di laptop ini, dan workflow
tidak boleh dipicu dari sesi ini). Yang sudah dicek: `python -I -m py_compile`, semua nama field terhadap JSON
DocType di `crates/*/doctypes`, endpoint dan bentuk payload terhadap `frappe/api/v1.py` develop dan
`crates/frappe_http` + `crates/frappe_core/src/resource.rs`, serta semua jalur kode skrip dengan server palsu
sederhana (bukan Frappe). Run pertama di CI kemungkinan besar menemukan beda sungguhan yang perlu dipilah.

## Cara menjalankan

Di CI, langkah **"Alur beli-jual Rust vs Python"** di `bench.yml` berjalan setelah langkah scheduler, dengan site,
token (`$RUNNER_TEMP/keys.json` dari `prepare.py keys`), dan URL yang sama dengan `smoke.py`. Langkah ini
menyalakan `erpnext-server` sendiri (tanpa `--scheduler`, log ke `rust-flow.log`, dicetak di akhir langkah),
menjalankan `flow.py`, lalu menghentikan server. Langkah ini jalan walau langkah sebelumnya gagal, asal gunicorn
hidup. Workflow berjalan otomatis saat `tools/bench/**` berubah di `main`, atau manual:

```powershell
gh workflow run bench.yml --repo harihandika/erpnext-rust               # main
gh workflow run bench.yml --repo harihandika/erpnext-rust --ref bench-flow
gh run watch --repo harihandika/erpnext-rust                            # pilih run-nya
```

Di bench lain (hanya site uji atau salinan database: skrip menjalankan setup wizard bila belum ada company, membuat
dan membatalkan 18 dokumen, dan mengubah Item Price `FLOW-ITEM`):

```bash
cd frappe-bench/sites
../env/bin/python /path/erpnext-rust/tools/bench/prepare.py <site> keys /tmp/keys.json
FLOW_PYTHON_URL=http://<site>:8000 FLOW_RUST_URL=http://<site>:8001 python /path/erpnext-rust/tools/bench/flow.py /tmp/keys.json
```

Kode keluar 1 bila ada `GAGAL`. Butuh Python 3.9+ (pustaka standar saja).

## Fixture (lewat Python :8000, aman dijalankan ulang)

`prepare.py` tidak membuat company, dan site dari `new-site` belum melewati setup wizard (belum ada UOM, grup,
price list, company). Maka:

| Fixture | Cara |
|---|---|
| Company `Flow Bench` (`FLB`, Indonesia, IDR) | Bila site belum punya company sama sekali: `POST /api/method/frappe.desk.page.setup_wizard.setup_wizard.setup_complete` dengan bagan akun `Standard`, zona waktu `Asia/Jakarta` (sama dengan `prepare.py`), tahun buku tahun ini. Bila gagal (mis. gunicorn `-t 120`) atau site sudah punya company lain: `POST /api/resource/Company` langsung |
| Akun perpetual inventory | Field Company yang kosong diisi dari akun daun bertipe sama: piutang, utang, pendapatan, HPP, `default_inventory_account`, `stock_received_but_not_billed`, `stock_adjustment_account`, Round Off, kas; juga `cost_center`, `round_off_cost_center`; `enable_perpetual_inventory` 1 |
| Fiscal Year | Dibuat bila tidak ada yang mencakup hari ini (WIB) |
| UOM `Nos` | Dibuat bila belum ada |
| Warehouse | `Stores - FLB` (dibuat Company); bila tidak ada, `Flow Stores` |
| Price List | `Standard Buying`, `Standard Selling` (mata uang company) |
| Item `FLOW-ITEM` | Item stok, FIFO, UOM `Nos`, grup daun pertama |
| Item Price | 1.250,75 (Standard Buying), 2.000,45 (Standard Selling); diubah bila beda |
| Supplier, Customer | `Flow Supplier`, `Flow Customer` (dicari lewat `supplier_name`/`customer_name`) |

## Skenario

Dijalankan dua kali dengan fixture yang sama: dulu lewat Python sampai semua dibatalkan, lalu lewat Rust. Karena
jalan Python kembali ke stok awal, saldo berjalan SLE dan antrean FIFO kedua jalan bisa dibandingkan langsung.
`remarks` (dan `reference_no` Payment Entry) memuat sisi dan cap waktu jalan.

| Langkah | Dokumen | Isi | Angka yang diharapkan |
|---|---|---|---|
| PO | Purchase Order | 10 x 1.250,75 dan 5 x 1.300,25 | total 19.008,75, dibulatkan 19.009 |
| PR1 | Purchase Receipt | 4 dari baris 1 (`purchase_order_item`) | 5.003 |
| PR2 | Purchase Receipt | sisa 6 dari baris 1 dan 5 dari baris 2 | 14.005,75 |
| PI | Purchase Invoice | 3 baris, masing-masing `po_detail` + `pr_detail` | 19.009 terutang, Round Off 0,25 |
| PE-Pay | Payment Entry Pay | kas -> utang, `references` ke PI | 19.009 |
| SO | Sales Order | 12 x 2.000,45 | 24.005,40, dibulatkan 24.005 |
| DN | Delivery Note | 12 (`against_sales_order` + `so_detail`) | HPP FIFO 10 x 1.250,75 + 2 x 1.300,25 = 15.108 |
| SI | Sales Invoice | 12 (`so_detail` + `dn_detail`), tanpa update stock | 24.005 terutang |
| PE-Receive | Payment Entry Receive | piutang -> kas, `references` ke SI | 24.005 |
| batal ... | semua di atas, urutan terbalik | `docstatus` 2 | ledger bersih nol |

Kenapa begini:

- **Submit dan batal**: `PUT /api/resource/<DocType>/<name>` dengan `{"docstatus": 1}` atau `{"docstatus": 2}`.
  Di Frappe ini `update_doc` -> `doc.save()` -> `check_docstatus_transition` (aksi submit/cancel dengan cek
  permission submit/cancel). Di Rust `resource::update_doc` -> `document::save` -> `transition`. Bukan
  `frappe.client.submit`/`cancel`: fungsi itu tidak didaftarkan di Rust, jadi lewat :8001 akan diteruskan ke
  Python dan yang diuji malah Python. Setiap tulisan jalan Rust dicek tidak dilayani gunicorn (header `Server`).
- **Tautan eksplisit**: baris dibangun dari dokumen sumber yang dibaca lewat Python (rate, qty, nama baris), seperti
  yang dilakukan mapper, tanpa memanggil `make_*`.
- **Field yang dikirim** cukup seperti yang sudah diisi form desk: company, pihak, mata uang dan kurs, price list,
  gudang, item, qty, rate, UOM, faktor konversi, tanggal kebutuhan/kirim (+7 hari), `credit_to`/`debit_to`, akun
  Payment Entry. Akun pendapatan/beban, cost center, tanggal posting, jatuh tempo, dan jadwal pembayaran dibiarkan
  diisi server (Python dan Rust masing-masing).
- **Dua rate beli dan total berpecahan**: FIFO Delivery Note mengambil dua lapis, dan pembulatan (`rounded_total`,
  `rounding_adjustment`, akun Round Off) ikut teruji. IDR tidak punya `smallest_currency_fraction_value`, jadi
  dibulatkan ke rupiah.

## Yang dibandingkan

Setelah setiap langkah, untuk voucher langkah itu (semua dibaca `GET /api/resource` lewat Python :8000):

| Bagian | Field |
|---|---|
| Dokumen (voucher dan dokumen sumbernya) | `docstatus`, `status`, mata uang dan kurs, `total_qty`, `total`, `net_total`, `base_net_total`, `total_taxes_and_charges`, `grand_total`, `base_grand_total`, `rounding_adjustment`, `rounded_total`, `base_rounded_total`, pihak; PO `per_received`/`per_billed`/`advance_paid`; PR/DN `per_billed`/`per_returned`; SO `per_delivered`/`per_billed`/`delivery_status`/`billing_status`/`advance_paid`; invoice `credit_to`/`debit_to`, `is_opening`, `outstanding_amount`, jatuh tempo (hari dari tanggal posting) |
| Baris item | item, qty, `stock_qty`, faktor, UOM, `price_list_rate`, `rate`, `amount`, `net_amount`, `base_net_amount`, gudang, cost center; PO `received_qty`/`billed_amt`; PR `received_qty`/`valuation_rate`/`billed_amt` dan tautan; PI `expense_account` dan tautan; SO `delivered_qty`/`billed_amt`; DN `incoming_rate`/`expense_account`/`billed_amt` dan tautan; SI `income_account` dan tautan |
| `payment_schedule` | termin, porsi, `payment_amount`, `outstanding`, `paid_amount`, nilai base, jatuh tempo (hari) |
| Payment Entry | tipe, pihak, akun dan mata uangnya, `paid_amount`, `received_amount`, nilai base, kurs, `total_allocated_amount`, `unallocated_amount`, `difference_amount`; `references`: dokumen, `total_amount`, `outstanding_amount`, `allocated_amount`, `exchange_rate`, `exchange_gain_loss` |
| Bin `FLOW-ITEM` | selisih langkah itu untuk `actual_qty`, `reserved_qty`, `ordered_qty`, `projected_qty` |
| GL Entry | `account`, `party_type`, `party`, `debit`, `credit`, nilai dalam mata uang akun, `account_currency`, `against`, `against_voucher_type`, `against_voucher`, `voucher_type`, `voucher_detail_no`, `cost_center`, `is_opening`, `is_advance`, `is_cancelled` |
| Stock Ledger Entry | `item_code`, `warehouse`, `voucher_type`, `voucher_detail_no`, `actual_qty`, `qty_after_transaction`, `incoming_rate`, `outgoing_rate`, `valuation_rate`, `stock_value`, `stock_value_difference`, `stock_queue`, `is_cancelled` (saat batal hanya identitas, `actual_qty`, `is_cancelled`: baris pembalik tidak diproses ulang Python, saldo berjalannya tidak dipakai siapa pun) |
| Payment Ledger Entry | `account_type`, `account`, `party_type`, `party`, `voucher_type`, `voucher_detail_no`, `against_voucher_type`, `against_voucher_no`, `amount`, `amount_in_account_currency`, `account_currency`, `delinked` |

Setelah semua dibatalkan, di tiap sisi: GL per akun, SLE per item-gudang, dan PLE per akun-pihak-dokumen bersih
nol; semua baris `is_cancelled`/`delinked` 1; dokumen `docstatus` 2 dan status `Cancelled`; Bin kembali ke nilai
sebelum jalan.

Normalisasi: nama dokumen dan baris anak diganti label (`PO`, `PR2.items#1`), karena nama kedua jalan berbeda.
Angka dibandingkan sebagai float dengan toleransi 1e-6 (dibulatkan 6 desimal). `against` diurutkan per bagian,
`stock_queue` diurai sebagai JSON. Baris ledger diurutkan menurut akun/pihak/dokumen lawan/qty/nominal, jadi urutan
penulisan tidak berpengaruh. Waktu, nama, `remarks`, dan `posting_date` tidak dibandingkan.

Keluaran: `ok`, `GAGAL` (dengan path dan nilai Python vs Rust; bila jumlah baris beda, semua baris kedua sisi
dicetak), `diketahui` (beda terdokumentasi, tidak menggagalkan), dan `catatan` di akhir.

## Beda yang diketahui

| Beda | Perlakuan |
|---|---|
| `reserved_qty`/`ordered_qty` Bin tidak diisi Sales/Purchase Order Rust (HANDOVER; "Belum" di `sales_order.rs`/`purchase_order.rs`). Akibatnya juga di PR/DN dan pembatalannya | `diketahui` bila Rust tidak mengubah field itu sama sekali. `projected_qty` ikut `diketahui` hanya bila selisihnya persis dijelaskan selisih `ordered_qty - reserved_qty` |
| Kolom teks berisi `""` dibaca struct Rust sebagai null (HANDOVER) | Python `""` / Rust `None` (atau `0`/`None` untuk angka) dicetak sebagai `catatan`, tidak menggagalkan. `"No"` vs `None` (mis. `is_opening`) tetap `GAGAL` |
| Delivery Note dibuat setelah Sales Order ditagih langsung tetap `per_billed` 0 di Rust (HANDOVER) | Tidak terpicu: Sales Invoice selalu menunjuk Delivery Note (`dn_detail`). Perlu skenario terpisah bila mau diuji |
| `GET` lewat Rust mengirim Float/Currency sebagai teks (`frappe_meta::value::decimal` menulis string) | Tidak terlihat di sini karena semua hasil dibaca lewat Python |

Fitur yang ditolak Rust "not supported yet" (update stock di invoice, retur, pajak Payment Entry, Item Tax Template,
dsb.) sengaja tidak dipakai. Bila tetap muncul, langkahnya `GAGAL` dengan pesan server, dan langkah yang
bergantung padanya dilewati (juga `GAGAL`).

## Belum dicakup

- Pajak (Sales/Purchase Taxes and Charges), diskon, Pricing Rule, Payment Terms Template, multi mata uang.
- Uang muka (Payment Entry ke order), pembayaran sebagian, retur, invoice yang menunjuk order saja.
- Serial/batch, beberapa gudang, landed cost, posting mundur (repost).
- Pembacaan lewat Rust (`GET` :8001) dibanding Python untuk dokumen transaksi.

## Usulan catatan status.json (FRM-11-001)

`dikerjakan`: "tools/bench/flow.py + langkah 'Alur beli-jual Rust vs Python' di bench.yml (branch bench-flow):
PO -> PR sebagian/sisa -> PI -> PE Pay, SO -> DN -> SI -> PE Receive, lalu batal terbalik; sekali lewat Python,
sekali lewat Rust di site yang sama, hasil dibaca lewat Python: dokumen (total, status, persen, item,
payment_schedule), selisih Bin, GL/SLE/PLE per voucher, dan ledger bersih nol setelah batal. Belum pernah
dijalankan; menunggu run bench.yml pertama dan pemilahan bedanya. Belum: pajak, termin, uang muka, retur,
multi mata uang."

## Status CI
- Run 51608200505 gagal di Clippy: unnecessary_lazy_evaluations di crates/erp_transactions/src/returns.rs:794 (`then(|| ...)`).
- Perbaikan: merge origin/order-controller (memakai `then_some`). Tidak ada perubahan pada flow.py atau bench.yml.
- Run 51612447777 (commit 409021d) hijau: fmt, clippy, tes memori, tes PostgreSQL.
- bench.yml pertama di `main` (run 51685529634): 18 beda.

## Perbaikan atas run 51685529634 (branch bench-fixes, belum diverifikasi CI)
Semua 18 beda berasal dari kode Rust; `flow.py` tidak diubah.

| Akar masalah | Gejala | Perbaikan |
|---|---|---|
| PR/DN tidak mengosongkan `price_list_rate` 0 sebelum `set_missing_values` | `price_list_rate` 0 di PR/DN (juga sebagai dokumen sumber PI/SI) | `erp_stock/src/trade.rs` |
| PI/SI mengisi `cost_center` header dari Company; Python hanya mengisi baris | `cost_center` GL baris utang/piutang, termasuk Payment Entry yang menyalin cost center SI | `purchase_invoice.rs`, `sales_invoice.rs` |
| Payment Entry tidak membaca ulang sisa referensi setelah submit/batal | `references.outstanding_amount` masih nilai sebelum bayar | `payment_entry.rs` (`update_reference_outstanding`) |
| Batal invoice menulis `outstanding_amount` 0 dari baris Payment Ledger yang sudah `delinked` | `outstanding_amount` invoice batal | `general_ledger.rs` |
| Batal invoice tidak melepas `against_voucher` GL Entry milik invoice itu | `against_voucher` di GL asli dan pembalik | `unreconcile.rs` (`remove_ledger_references`) |

Tes: `parity_prices_outstanding_and_cancel` di `crates/erp_accounts/tests/buy_sell_cycle.rs`.
