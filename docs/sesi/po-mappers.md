# Sesi po-mappers: mapper Purchase Order ke Purchase Receipt dan Purchase Invoice

Branch: `po-mappers`, dari `order-controller` (`68a2960`). File yang diubah: `crates/erp_buying/src/mappers.rs`
(baru), `crates/erp_buying/src/lib.rs`, `crates/erp_accounts/tests/po_mappers.rs` (baru), dan dokumen ini.
`status.json`, `HANDOVER.md`, `Cargo.toml`, `data/*`, dan crate bersama tidak diubah; tabel di bawah untuk
disalin ke sana.

## Status CI

Belum dikompilasi dan belum dijalankan: sesi ini tidak boleh menjalankan `cargo build/check/test/clippy`. Hanya
`cargo fmt --all` yang dijalankan. Semua API yang dipakai sudah dicek dengan membaca definisinya, tetapi status di
bawah baru boleh dinaikkan ke `selesai` setelah CI hijau (fmt, clippy `-D warnings`, tes memori dan PostgreSQL).

## Yang dikerjakan

Port `erpnext/buying/doctype/purchase_order/mapper.py` (frappe/erpnext develop `d3b730007`) di atas
`frappe_core::mapper::get_mapped_doc`, didaftarkan oleh `erp_buying::register`:

| Path whitelist | Fungsi Rust | Python |
|---|---|---|
| `erpnext.buying.doctype.purchase_order.mapper.make_purchase_receipt` | `erp_buying::mappers::make_purchase_receipt` | `make_purchase_receipt` |
| `erpnext.buying.doctype.purchase_order.mapper.make_purchase_invoice` | `erp_buying::mappers::get_mapped_purchase_invoice` | `make_purchase_invoice` / `get_mapped_purchase_invoice` |

Argumen sama dengan Python: `source_name`, `target_doc` (objek atau teks JSON), `args` (objek atau teks JSON,
`filtered_children`). Metode HTTP semua (`@frappe.whitelist()` tanpa `methods`). Hasilnya draf belum disimpan.

- Purchase Receipt: sisa qty `qty - received_qty - qty di target_doc`; bila sudah habis, sisa toleransi
  `max_receivable_qty` (allowance Item atau Stock Settings, dibulatkan ke bawah untuk UOM bilangan bulat). Baris
  drop ship (`delivered_by_supplier`), ditutup, atau tidak dipilih dilewati. `stock_qty`, `amount`,
  `base_amount` dihitung seperti `update_item`. Rujukan `purchase_order`, `purchase_order_item`, `bom`,
  `material_request(_item)`, `sales_order(_item)`, `wip_composite_asset`.
- Purchase Invoice: sisa qty `qty - qty tertagih - qty di target_doc` (`get_invoiced_qty_against_po_items`: Purchase
  Invoice submit, retur hanya bila `update_billed_amount_in_purchase_order`, dalam UOM baris order). Baris yang
  qty-nya sudah tertagih penuh tetapi `billed_amt < amount` ikut dengan qty 0. Cost center: baris order, Project,
  `buying_cost_center` Item Default, lalu Item Group. Header `party_account_currency`, `supplier_warehouse`;
  `payment_terms_template` tidak disalin. Rujukan `purchase_order`, `po_detail`, `material_request(_item)`,
  `wip_composite_asset`.
- Baris harga satuan (`has_unit_price_items` dan qty 0) mengikuti Python: PR qty 0, PI qty 0, dipetakan sekali.
- `target_doc`: baris yang sudah ada mengurangi sisa (`get_qty_already_mapped`), pajak draf diganti pajak order
  (`reset_value`), baris baru ditambahkan di belakang.
- Sesudah dipetakan (`set_missing_values` mapper): `set_transaction_date_exchange_rate` (Buying Settings),
  `set_missing_values(for_validate=False)` mesin transaksi bila Supplier ada, `calculate_taxes_and_totals`,
  `use_serial_batch_fields` dari Stock Settings. Purchase Invoice juga `set_advances` (bila
  `allocate_advances_automatically`), jadwal pembayaran (`PaymentScheduleService.set_payment_schedule`), dan
  `credit_to = find_party_account(Supplier)`.

Tes: `crates/erp_accounts/tests/po_mappers.rs` (memori dan PostgreSQL, diserialkan per file):
`order_to_receipt_to_invoice` (PO -> PR sebagian -> PR sisa -> draf kosong; toleransi 50% memberi 5; PO -> PI
ditolak karena sudah diterima; PR -> PI lewat `erp_stock::mappers::make_purchase_invoice` sampai PO `Completed`),
`order_to_invoice_before_receipt` (PO -> PI disimpan dan di-submit, `credit_to`, cost center, jadwal pembayaran, PO
`To Receive`), `get_items_from_order` (`filtered_children`, `target_doc` tanpa duplikat, panggilan lewat
`method::execute` dengan `args` teks JSON, baris tertagih di bawah nilai dengan qty 0, baris ditutup dan drop ship),
`unsupported_orders_are_rejected` (order draf, order subkontrak, order tidak ada).

## Saran status

| ID | Status | Catatan |
|---|---|---|
| BUY-06-004 | dikerjakan | `make_purchase_receipt` PO -> PR: `erp_buying::mappers` (target_doc, filtered_children, toleransi penerimaan, unit price); tes `erp_accounts/tests/po_mappers.rs`. Belum lulus CI. Subkontrak ditolak. Naikkan ke `selesai` bila CI hijau. |
| BUY-06-002 | dikerjakan | `make_purchase_invoice`/`get_mapped_purchase_invoice` PO -> PI: qty tertagih, baris di bawah nilai, cost center, jadwal pembayaran, uang muka, `credit_to`; tes `erp_accounts/tests/po_mappers.rs`. Belum lulus CI. Subkontrak ditolak; PI dari PO yang sudah diterima ditolak controller PI saat disimpan (FIFO belum). |
| SUB-06-001 | - | Fungsi yang sama dengan BUY-06-004, tetapi bagian subkontraknya belum: order subkontrak ditolak "not supported yet". |

## Belum

- Purchase Order subkontrak (`is_subcontracted`): kedua mapper menolak dengan "... is not supported yet".
- `make_subcontracting_order` (BUY-06-003) dan `make_inter_company_sales_order` (path PO belum didaftarkan; logikanya
  sudah ada di `erp_accounts::mappers::make_inter_company_transaction(ctx, "Purchase Order", ..)`, tetapi
  `erp_buying` tidak boleh bergantung pada `erp_accounts`).
- `check_account_permission` pada akun hutang (`get_party_account`).
- Parameter `ignore_permissions` `get_mapped_purchase_invoice` tidak dipaparkan (lihat permintaan 2).

## Beda dengan Python

1. Draf Purchase Invoice dari PO yang barisnya sudah diterima sama dengan Python, tetapi controller Purchase Invoice
   Rust menolaknya saat disimpan (`require_fulfilment_link`: "already fulfilled ... pr_detail"). Python menerima dan
   membagi tagihan ke Purchase Receipt secara FIFO. Jalur PR -> PI berjalan.
2. Form ERPNext memanggil mapper lewat `frappe.model.mapper.make_mapped_doc` (tombol Create) dan `map_docs` (Get
   Items From). Keduanya belum ada di Rust, jadi diteruskan ke Python dan Python menjalankan mapper Python. Mapper
   Rust baru terpakai bila path di atas dipanggil langsung (permintaan 1).
3. `set_missing_values` dokumen tujuan hanya dijalankan bila Supplier ada (pola controller Purchase Order Rust).
   Python selalu menjalankannya.
4. Item yang tidak ada: Python gagal (`TypeError` di `get_allowance_for`, `DoesNotExistError` di
   `get_item_defaults`); Rust memakai allowance 0 dan default kosong.
5. `before_mapping`/`after_mapping` dan `set_onload("load_after_mapping")` tidak ada di `get_mapped_doc` Rust.
6. Angka hasil mapper berupa `f64` tanpa pembulatan, sama dengan aritmetika float Python di `update_item`.

## Permintaan untuk crate bersama

1. `frappe_core`: `frappe.model.mapper.make_mapped_doc` dan `map_docs` di Rust yang memanggil method whitelist
   Rust bila terdaftar (selain itu diteruskan ke Python), termasuk `selected_children` dan `frappe.flags.args`.
2. `frappe_core::mapper::get_mapped_doc` / `permissions::check`: cara melewati cek izin (`ignore_permissions=True`
   Python), mis. menghormati `ctx.flags.ignore_permissions`.
3. `erp_transactions::order_links` / `erp_accounts`: pembagian tagihan FIFO invoice yang hanya menunjuk order ke
   Purchase Receipt (agar PO -> PI sesudah penerimaan bisa disimpan seperti Python).
4. `erp_accounts::mappers`: daftarkan `erpnext.buying.doctype.purchase_order.mapper.make_inter_company_sales_order`
   ke `make_inter_company_transaction(ctx, "Purchase Order", source_name)`.
5. `status.json` dan `HANDOVER.md`: salin tabel saran status di atas.
