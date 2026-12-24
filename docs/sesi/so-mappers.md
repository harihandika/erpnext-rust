# Sesi so-mappers: mapper Sales Order ke Delivery Note dan Sales Invoice

Branch: `so-mappers` (dari `order-controller` commit `68a2960`). File yang diubah hanya `crates/erp_selling/src/`,
`crates/erp_accounts/tests/so_mappers.rs` (baru), dan dokumen ini. `status.json`, `HANDOVER.md`, `Cargo.toml`, dan
crate bersama tidak diubah; tabel di bawah untuk disalin ke sana.

**Belum dikompilasi dan belum dites**: sesuai aturan pemilik, `cargo build/test/clippy` tidak dijalankan (antivirus
kantor). Yang dijalankan hanya `cargo fmt --all`. Verifikasi menunggu CI.

## Yang dikerjakan

Modul baru `crates/erp_selling/src/mappers.rs`, didaftarkan dari `erp_selling::register` (`mappers::register`).
Fungsi whitelist (path sama dengan yang dipanggil `sales_order.js`):

| Path | Argumen | Isi |
|---|---|---|
| `erpnext.selling.doctype.sales_order.mapper.make_delivery_note` | `source_name`, `target_doc`, `kwargs` | draf Delivery Note |
| `erpnext.selling.doctype.sales_order.mapper.make_sales_invoice` | `source_name`, `target_doc`, `args` | draf Sales Invoice |

Fungsi hanya didaftarkan bila controller Delivery Note / Sales Invoice sudah terdaftar (`reg.resource(..)`), jadi
`erp_selling::register` harus dipanggil sesudah `erp_stock::register` dan `erp_accounts::register` (urutan di
`erpnext_server::registry()` sudah begitu). Tanpa itu fungsinya tetap milik Python.

`make_delivery_note` (port `mapper.py` baris 222-411):
- `get_mapped_doc` (frappe_core) dengan `validation docstatus=1`, `field_map` (`commission_rate`; baris: `rate`,
  `name -> so_detail`, `parent -> against_sales_order`), Sales Taxes and Charges, dan Sales Team (`add_if_empty`).
- `condition`: sisa qty (`qty - delivered_qty`), baris harga satuan (`has_unit_price_items` dan qty 0), tanpa
  `delivered_by_supplier`, `skip_delivery`, atau `closed`; `filtered_children`.
- `remaining_qty`: bila order sudah 100% terkirim (atau baris dipilih di `filtered_children`), baris boleh dikirim
  lagi sampai `max_deliverable_qty` (kelonggaran `over_delivery_receipt_allowance` Item atau Stock Settings,
  dibulatkan ke bawah untuk UOM `must_be_whole_number`).
- `update_item`: qty, amount, base_amount sisa; cost center dari Project lalu `buying_cost_center` Item / Item Group.
- `set_missing_values` milik mapper: `ignore_pricing_rule`, `set_missing_values` mesin transaksi, `set_po_nos`,
  `calculate_taxes_and_totals`, `set_use_serial_batch_fields`, alamat company (`get_company_address`), packed items
  dikosongkan.
- `kwargs` yang didukung: `filtered_children`, `skip_item_mapping`, `ignore_pricing_rule`, `for_reserved_stock`
  (lihat penolakan). Objek atau teks JSON.

`make_sales_invoice` (port `mapper.py` baris 422-668):
- `get_mapped_doc` dengan `field_map` (`party_account_currency`, `commission_rate`; baris: `name -> so_detail`,
  `parent -> sales_order`), `field_no_map` `payment_terms_template`, pajak, dan Sales Team.
- `get_invoiced_qty_by_item` tanpa SQL: Sales Invoice Item submit per `so_detail`, termasuk credit note yang
  membalik pengiriman (`get_credit_note_return_criterion`); `get_qty_net_of_returns`; `get_pending_qty`.
- `condition`: `is_amount_billable` (kelonggaran `over_billing_allowance` Item atau Accounts Settings),
  `is_qty_billed_below_amount`, baris harga satuan, `closed`, `filtered_children`, `skip_item_mapping`.
- `update_item`: amount sisa (`amount - billed_amt`), base_amount, qty sisa, cost center Project lalu
  `selling_cost_center` Item / Item Group, `enable_deferred_revenue` dari Item.
- postprocess: `set_missing_values`, `set_po_nos`, total, `set_use_serial_batch_fields`, alamat company, poin loyalty
  Shopping Cart, `debit_to` (`get_party_account`), uang muka bila `allocate_advances_automatically`, dan jadwal
  pembayaran bila Accounts Settings `automatically_fetch_payment_terms`.

Field `no_copy` milik DocType tujuan ikut tidak disalin (`map_fields` Python memeriksa sumber dan tujuan; mis.
`po_no` Delivery Note, `cost_center` Delivery Note Item), lewat `field_no_map`.

Tes: `crates/erp_accounts/tests/so_mappers.rs` (memori dan PostgreSQL lewat `test_store`):
- `sales_order_to_delivery_note`: SO 10 -> DN (qty, rate, `against_sales_order`, `so_detail`, `po_no`, total), DN 4
  disimpan dan disubmit (SO 40%), mapper lagi memberi sisa 6, submit (SO 100%, To Bill), mapper lagi tanpa baris,
  `skip_item_mapping` dari teks JSON.
- `sales_order_to_sales_invoice`: SO 5 -> SI (`debit_to`, `sales_order`, `so_detail`, total), SI 2 disubmit (SO
  ditagih 40%), sisa 3, submit (100%, To Deliver), mapper lagi tanpa baris.
- `mapper_options_and_rejections`: `filtered_children` (objek dan teks JSON), `target_doc` ditolak untuk kedua
  mapper, `for_reserved_stock` dengan Stock Reservation Entry terbuka ditolak (tanpa flag itu tetap dipetakan),
  Sales Order draft ditolak (`docstatus=1`).

## Usulan status

| Tugas | Status usulan | Catatan |
|---|---|---|
| SEL-06-010 | dikerjakan | `make_delivery_note` diport (sisa qty, kelonggaran kirim, `filtered_children`, `skip_item_mapping`, `ignore_pricing_rule`, postprocess); ditolak: `target_doc`, `for_reserved_stock` dengan reservasi terbuka, Product Bundle; belum lulus CI |
| SEL-06-016 | dikerjakan | `make_sales_invoice` diport (sisa tagihan bersih retur/credit note, kelonggaran tagih, harga satuan, `debit_to`, uang muka, termin otomatis); ditolak: `target_doc`, Product Bundle, SO subkontrak; belum lulus CI |
| SEL-04-001 | dikerjakan | bagian `make_delivery_note` dan `make_sales_invoice` dari `mapper.py` sudah ada (`erp_selling::mappers`) |

## Belum dikerjakan

- `target_doc` ("Get Items From" ke dokumen yang sedang diisi, termasuk `get_qty_already_mapped`): ditolak.
- `for_reserved_stock` bila order punya Stock Reservation Entry yang belum terkirim penuh: ditolak (Python membuat
  baris per reservasi dengan gudang dan serial/batch-nya). Tanpa reservasi terbuka hasilnya sama dengan Python.
- Product Bundle (`make_packing_list`, `set_serial_batch_for_bundle_reservation`): baris bundle ditolak.
- Sales Order subkontrak ke Sales Invoice (`add_self_rm`): ditolak.
- `delivery_dates` dan `until_delivery_date`: di Python hanya datang dari `frappe.flags.args` yang diisi
  `frappe.model.mapper.make_mapped_doc`; fungsi itu belum ada di Rust, jadi tombol form tetap lewat Python.
- `frappe.flags.bulk_transaction` (DN kosong dibuang, `set_new_name`): tidak berlaku untuk panggilan langsung.

## Beda dengan Python

- Gabungan `po_no` diurutkan menurut kemunculan pertama (Python memakai `set`, urutannya acak).
- `get_address_display` (mesin transaksi) tidak memeriksa izin baca Address (`render_address(check_permissions)`).
- Bila Item baris tidak ada, cost center tidak diubah (Python melempar error dari `get_item_defaults`).
- Kelonggaran global memakai nilai default field bila Stock/Accounts Settings belum pernah disimpan
  (`value::setting`), sama seperti helper mesin transaksi lain.
- Argumen `ignore_permissions` Sales Invoice tidak dibaca (selalu dibuang `method::execute`, seperti HTTP Python).
- Pesan dari `set_missing_values` dikirim lewat `msgprint`.
- Draf Sales Invoice dari baris order yang sudah dikirim memang dibuat (seperti Python), tetapi controller Sales
  Invoice Rust menolaknya saat disimpan (`require_fulfilment_link`: pembagian tagihan FIFO ke Delivery Note belum
  diport). Untuk alur SO -> DN -> SI, pakai mapper Delivery Note -> Sales Invoice (`erp_stock`).

## Permintaan untuk crate bersama

- `frappe_core::mapper::map_fields`: lewati juga field `no_copy` DocType tujuan, seperti Python. Sekarang
  `erp_selling::mappers` menambahkannya sendiri ke `field_no_map`; mapper lain yang memakai `get_mapped_doc`
  (`erp_transactions::returns`, `subcontracting_controller`) mungkin terkena beda yang sama.
- `frappe_core`: endpoint `frappe.model.mapper.make_mapped_doc` dan `map_docs` yang memanggil mapper Rust terdaftar
  dan meneruskan `args` (`frappe.flags.args`: `delivery_dates`, `until_delivery_date`, `for_reserved_stock`) serta
  `selected_children`. Tanpa itu tombol "Create" di form Sales Order tidak sampai ke Rust.
- `erp_transactions`: `get_allowance_for` publik (sekarang privat di `order_links::allowance`); `erp_selling`
  menyalinnya. `set_po_nos` dan `get_company_address` juga layak dipindah ke mesin transaksi karena controller
  Delivery Note/Sales Invoice butuh versi `for_validate`.
- `erp_stock`: pengiriman dari reservasi stok dan packing list Product Bundle, supaya penolakan di atas bisa dicabut.
- `erp_transactions::order_links`: pembagian tagihan invoice yang hanya menunjuk order ke Delivery Note (FIFO).
