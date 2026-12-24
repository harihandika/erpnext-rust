# Sesi stock

Branch `claude/stock-d33655`. Crate `erp_stock_core` dan `erp_stock`. Commit CI lulus penuh (memori dan
PostgreSQL): `b1a76ab` (run 51236529716).

**Keadaan CI sekarang (run 51509630524, commit `4c38b7b`):** Format, Clippy, semua tes memori, dan semua tes
Stock di PostgreSQL lulus. Satu-satunya yang gagal adalah `erp_accounts/tests/banking.rs` di PostgreSQL (`out of
shared memory` / `max_locks_per_transaction`), modul lain. Perbaikannya ada di `frappe_core` pada commit `6a14536`
(branch `claude/trx-engine-881cf6`), belum ada di `main`. Karena run belum hijau penuh, tugas yang dikerjakan
sesudah `b1a76ab` tetap `dikerjakan`.

| Tugas | Status | Catatan |
|---|---|---|
| STK-02-005 Item | dikerjakan | `erp_stock_core::item`: autoname (naming series/Item Code), validasi UOM dan faktor konversi, tipe item, naming series serial/batch, stok awal, shelf life, BOM, kode pelanggan, pajak, barcode, reorder, varian (atribut, rentang numerik, duplikat), aset tetap, sampel, default per company, kunci field setelah ada transaksi/SLE, valuasi; `on_update` menyalin nama/deskripsi/brand ke Item Price; `on_trash` menghapus Bin, Item Price, dan varian. Belum: Stock Reconciliation stok awal, Item Price otomatis dari `standard_rate`, `update_variants`, kode varian otomatis, varian manufacturer, rename/merge, checksum barcode. |
| STK-02-001 Batch | dikerjakan | `erp_stock_core::batch`: nomor batch unik per Item (tanpa beda huruf besar/kecil), penamaan (series Item, Stock Settings, atau hash), `use_batchwise_valuation`, tanggal produksi dan kedaluwarsa. Belum: `split_batch`, qty batch per bundle, `revert_series_if_last`. |
| STK-02-017 Serial No | dikerjakan | Nomor seri unik per Item, gudang hanya lewat transaksi (`via_stock_ledger`), status pemeliharaan, field stok terkunci, cek pemakaian di SLE saat hapus, job harian `update_maintenance_status`. Belum: pemilihan nomor seri otomatis untuk transaksi keluar. |
| STK-02-013 Putaway Rule | dikerjakan | Validasi duplikat, gudang, item stok, company, kapasitas, prioritas; `available_capacity`; `apply_putaway_rule` (golden 300 kasus, `tools/golden/putaway.py`); cek kapasitas di Purchase Receipt, Stock Entry, Stock Reconciliation. Belum: endpoint `apply_putaway_rule` untuk formulir. |
| STK-03-005 Stock Settings | selesai | Default global, pengaturan serial/batch, kunci metode valuasi, `check_pending_reposting`, stock reservation, `do_not_use_batchwise_valuation`. |
| STK-03-001 Delivery Settings | selesai | Lampiran dispatch harus Print Format Delivery Note. |
| STK-03-003 Quick Stock Balance | selesai | Whitelist `get_stock_item_details` (permission, barcode, qty dan nilai per tanggal, gudang grup). |
| STK-04-053 item_series.py | selesai | `erp_stock_core::item_series`; golden 600 kasus vs Python (`tools/golden/item_series.py`). |
| STK-04-005 stock/utils.py | dikerjakan | `child_warehouses`, `leaf_warehouses`, `stock_value_on`, `balance_qty_on`; laporan memakai `include_uom` dan pesan reposting di `erp_stock::reports`. |
| STK-07-047 Stock Projected Qty | selesai | Script Report: filter company, gudang (subtree), item, item group, brand, `include_uom`, POS reserved (bila DocType POS Invoice terdaftar), batas company dari User Permission. |
| STK-07-043 Stock Ledger | dikerjakan | Script Report: rentang tanggal, filter item/brand/item group/gudang/voucher/project/company, User Permission gudang, baris `'Opening'` (termasuk Opening Stock pada tanggal awal), qty masuk/keluar Stock Reconciliation, `include_uom`. Belum: Inventory Dimension, filter batch dan pemecahan Serial and Batch Bundle, kolom label nomor seri/batch. |
| STK-05-014 Stock Entry (tambahan sesi ini) | dikerjakan | Repost antar gudang untuk Material Transfer (entri masuk mengikuti rate keluar, gudang tujuan dihitung ulang) dan tautan Material Request. Commit `b51232c`, `b25e0d2`. Belum: Manufacture/Repack/subkontrak/disassemble (dan repost barang jadi), serial/batch, transit, work order. |
| STK-05-009 Quality Inspection | dikerjakan | Controller lengkap dengan formula (pengganti `safe_eval`); golden 750 reading dan 1500 formula (`tools/golden/quality_inspection.py`). Commit `6be1d2c` (run 51232801368). Belum: `on_discard`, query item/inspeksi, pembuatan dari BOM, dan kewajiban inspeksi pada transaksi stok (butuh `stock_controller`). |
| STK-05-005 Material Request | dikerjakan | Validasi, status, stop/lanjut, `indented_qty` Bin, `requested_qty` Sales Order, `ordered_qty`/`per_ordered` dari Stock Entry dengan `mr_qty_allowance`. Commit `b25e0d2` (run 51233959061). Belum: Production Plan, Work Order, Job Card, Budget, `validate_with_previous_doc` Sales Order, harga dari Price List, mapper (`make_purchase_order` dkk), reorder otomatis. |
| STK-07-042 Stock Balance | dikerjakan | Script Report inti: saldo awal/masuk/keluar/akhir per item-gudang, filter company, tanggal, item, item group, brand, gudang, warehouse type, `include_uom`, baris nol. Commit `5d3517e`. Belum: Stock Closing Balance, Inventory Dimension, Adjustment Entry, reserved stock, umur stok, atribut varian, UOM alternatif. |
| STK-05-007 Pick List | dikerjakan | Lokasi dari saldo Bin, batch (FEFO/FIFO), atau nomor seri dikurangi pegangan lain; `picked_qty`/`per_picked` Sales Order; `picked_qty` Material Request; `transferred_qty` dan status dari Stock Entry. Belum: Product Bundle, Work Order, Stock Reservation, Delivery Note, pemotongan pegangan melebihi sisa pesanan. |
| STK-07-003, 007, 008, 009, 011, 020, 021, 029 | dikerjakan | BOM Search, COGS By Item Group (golden 200 kasus, `tools/golden/cogs_tree.py`), Delayed Item/Order Report, FIFO Queue vs Qty After Transaction, Item Variant Details, Item Where Used, Product Bundle Balance. Tes `tests/report_lists.rs`, `tests/cogs_golden.rs`. |
| STK-07-040 Stock Ageing | dikerjakan | `erp_stock::reports::ageing`: antrean FIFO/LIFO, slot serial dan batch, transfer dalam voucher, retur pembelian, Stock Reconciliation, rata-rata bergerak; golden 200 kasus (`tools/golden/stock_ageing.py`, per gudang dan per item). Belum: Stock Closing Balance, netting Adjustment Entry, retur subkontrak, label serial/batch. |
| STK-09-001, 002, 003, 004, 005, 014, 025, 027, 033, 044, 045, 057 | dikerjakan | `erp_stock::endpoints` (tes `tests/endpoints.rs`): `get_stock_balance`, `get_latest_stock_qty`, `get_incoming_rate` (tanpa bundle/Standard Cost), `scan_barcode`, pohon gudang, qty batch, ambil nomor seri, pencarian kecil, dashboard item dan sumber chart. Belum: dashboard kapasitas gudang, `split_batch`, `make_stock_entry` dashboard, Standard Cost. |
| STK-04-056, 062, STK-04-066 sebagian | dikerjakan | `item_dashboard.py` dan sumber chart nilai stok, di `erp_stock::endpoints`. |
| STK-05-010, STK-08-001, 002, 005, STK-04-054, STK-09-028 | dikerjakan | Controller Repost Item Valuation (`erp_stock_core::reposting`), antrean dan job (`erp_stock::reposting`), audit Stock Ledger mingguan, endpoint `execute_repost_item_valuation` dan `bulk_restart_reposting`. Tes `tests/reposting.rs`. Belum: repost paralel, penggabungan antrean, email galat, `recreate_stock_ledgers`, hitung ulang valuation rate. |
| STK-05-017, STK-07-032, STK-09-043 | dikerjakan | `erp_stock::stock_reservation`: validasi, status, qty yang boleh dicadangkan, serial/batch otomatis, `stock_reserved_qty`, `reserved_stock` Bin, pemotongan dan pengembalian oleh Delivery Note, penjagaan stok tercadang di ledger, endpoint buat/batal/daftar reservasi, laporan Reserved Stock. Tes `tests/reservation.rs`. Belum: reservasi produksi (`StockReservation`, pindah antar voucher), Pick List/Purchase Receipt sebagai sumber, Packed Item, cek serial/batch tercadang pada pengeluaran otomatis. |
| STK-05-013, STK-09-035 | dikerjakan | Stock Closing Entry: `erp_stock_core::closing` (validasi, status, pembekuan periode tertutup, tanda `Outdated` pada entri mundur dan repost), `erp_stock::closing` (Stock Closing Balance per item-gudang dan batch dari penutupan sebelumnya + SLE, antrean FIFO, `enqueue_job`, `regenerate_closing_balance`; dibuat langsung saat submit, bukan job latar). Tes `tests/closing.rs`. Belum: Inventory Dimension, pemakaian saldo penutupan oleh Stock Balance dan Stock Ageing. |
| STK-07-041, STK-07-054 | dikerjakan | `erp_stock::reports::analytics`: Stock Analytics (mingguan sampai tahunan, qty/nilai, saldo dibawa antar periode, chart) dan Warehouse wise Item Balance Age and Value (kolom per gudang, umur FIFO). Tes `tests/analytics.rs`. Belum: golden vs Python. |
| STK-07-002, STK-07-005, STK-07-038 | dikerjakan | `erp_stock::reports::serial_batch`: Available Serial No (saldo nomor seri dibawa dari sebelum `from_date`, kolom nomor fisik), Serial and Batch Summary, Batch Split Tree. Tes `tests/serial_batch.rs`. Belum: golden vs Python. |
| STK-07-013, STK-07-014, STK-07-039, STK-09-048, STK-09-049, STK-09-050 | dikerjakan | Incorrect Serial No Valuation, Incorrect Serial and Batch Bundle + `fix_sabb_entries`, Serial and Batch Wise Stock Balance (`reports::{serial_checks,batch_balance}`), pencarian voucher type/nomor seri/batch dan `has_stock_closing_entry_before`. Tes `tests/serial_batch.rs`. Belum: golden vs Python, netting Adjustment Entry. |
| STK-07-010, STK-07-030 | dikerjakan | Delivery Note Trends dan Purchase Receipt Trends (`reports::trends`: based on, group by, periode, baris total, chart top 10). Tes `tests/trade.rs`. Belum: golden vs Python. |
| STK-09-007, 008, 017, 018, 024, 026, 039, 041 | dikerjakan | `erp_stock::voucher_api`: tutup/buka DN dan PR, supplier default dan PO per supplier, Material Request menurut supplier, transit entry, `get_items`/`get_stock_balance_for`/`get_difference_account` rekonsiliasi, `get_uom_details`/`get_warehouse_details`, pencarian Quality Inspection, `company_query`. Tes `tests/voucher_api.rs` (PO per supplier hanya jalur penolakan: controller Purchase Order ada di `erp_buying`). |
| STK-09-012, 022, 024 | dikerjakan | `voucher_api`: `item.get_item_details`, `make_opening_stock_entry`, Pick List `get_item_details`/`get_stock_availability`/`get_pick_list_query`, `make_lcv`. Belum: `get_asset_naming_series` (modul aset), `get_pending_work_orders` (Work Order), mapper Pick List (STK-09-021). |
| STK-09-046 | dikerjakan | `erp_stock::item_api`: `get_item_details`, `get_item_tax_template`/`map`/`info`, `get_conversion_factor`, `get_projected_qty`, `get_bin_details`, `get_batch_qty`, `get_valuation_rate`, `get_serial_no` (mesin di `erp_transactions`). Belum: `get_pos_profile`, `apply_price_list`, `get_batch_based_item_price`, `calculate_service_end_date`, `get_default_bom`, `get_blanket_order_details`. |
| STK-09-006, 016, 019, 040, 042, 051, 052, 053, 054, 055 | dikerjakan | `erp_stock::action_api` (tes `tests/action_api.rs`): `Bin.recalculate_values`, empat endpoint Landed Cost Voucher, `get_items_from_product_bundle`, `make_stock_entry`, `convert_to_item_wh_reposting`, aksi laporan (repost, perbaikan SLE batal, `update_batch_qty`, `sync_serial_no_status` yang dikerjakan langsung, bukan job). |
| STK-09-013, 020 | dikerjakan | `get_alternative_items` dan `packing_slip.item_details` sudah ada di `erp_stock::endpoints`. |
| STK-09-029, 030, 031, 032 | dikerjakan | `erp_stock::sabb_api` (tes `tests/sabb_api.rs`): `get_auto_data`, `get_serial_batch_ledgers`, `add_serial_batch_ledgers`, pindai/nomor/duplikat, `item_query`, CSV, `upsert_bundle_entries`, `get_bundle_entries`, `add_serial_batch`, `set_warehouse`. Ekspor CSV mengembalikan teks (bukan unduhan). |
| STK-09-021, 036, 037 | dikerjakan | `erp_stock::picking_api` (tes `tests/picking_api.rs`): draf Delivery Note dan Stock Entry dari Pick List (belum: Work Order, Job Card, Product Bundle, tujuan Sales Invoice; draf tidak disimpan), `validate_sample_quantity`, `move_sample_to_retention_warehouse`, `get_expired_batch_items`, `get_fg_mapping`/`set_fg_mapping`. |
| STK-04-018 | dikerjakan | Retur DN/PR di `returns.rs` (validasi terhadap dokumen asal, rate dari ledger asal, serial/batch dari baris asal, `returned_qty`/`per_returned`/status). Belum: retur tanpa Return Against, baris tanpa rujukan baris asal, rejected qty, packed item, revaluasi saat dokumen asal di-repost |
| STK-09-009 | dikerjakan | `make_sales_return` ada; `make_inter_company_purchase_receipt` belum |
| STK-09-023 | dikerjakan | `make_purchase_return` ada; retur dari gudang rejected dan mapper inter company belum |
| STK-07-037 | dikerjakan | Laporan di `reports/traceability.rs`, tes dengan entri Repack yang ditulis langsung (Repack sendiri belum diport). Belum: golden test terhadap Python |
| STK-04-009 | dikerjakan | `make_sales_invoice`, `make_sales_return`, packing slip, delivery trip, installation note, shipment di `mappers.rs`. Belum: transaksi inter company |
| STK-04-012 | dikerjakan | Mapper Pick List ke Delivery Note/Stock Entry di `picking_api.rs`; rincian belum (lihat STK-09-021) |
| STK-04-015 | dikerjakan | Mapper Material Request di `mappers.rs`. Belum: pemberitahuan item jasa, supplier bawaan |
| STK-04-019 | dikerjakan | GL Purchase Receipt di `purchase_receipt_gl.rs`. Belum: rejected material, akun selisih per divisi, baris pada rate invoice |
| STK-04-030 | dikerjakan | Endpoint inline editor di `sabb_api.rs` |
| STK-04-032 | dikerjakan | Endpoint Serial and Batch Bundle di `sabb_api.rs` |
| STK-04-040 | dikerjakan | `make_purchase_invoice`, `make_purchase_return` di `mappers.rs`. Belum: retur gudang rejected, inter company |
| STK-04-050 | dikerjakan | Quality Inspection wajib di `inspection.rs`. Belum: peringatan (`msgprint`) |
| STK-04-051 | dikerjakan | `make_stock_entry` di `action_api.rs` |
| STK-04-061 | dikerjakan | Impor CSV bundle di `sabb_api.rs` |
| STK-04-031 | dikerjakan | Akun sementara dan GL item non-stok di Purchase Receipt. Belum: pembalikan saat Purchase Invoice (milik `erp_accounts`: `get_order_billing_provisional_reversals` dan komposer GL invoice) |
| STK-04-056, STK-04-062 | dikerjakan | Sudah ada di `endpoints.rs` (dashboard item, chart nilai stok per Item Group) |
| STK-04-059 | dikerjakan | `warehouse_capacity_dashboard.get_data` di `endpoints.rs` |
| STK-05-014 Stock Entry (Repack, Manufacture) | dikerjakan | Tanpa BOM/Work Order: rate barang jadi dari nilai bahan. Belum: BOM, secondary item, Disassemble; repost atas entri Repack yang rate bahannya berubah masih ditolak |
| STK-05-015 biaya tambahan Stock Entry | dikerjakan | `base_amount`, pembagian per baris masuk (`basic_amount` atau qty), masuk rate valuasi, GL ke akun biaya, ikut repost transfer. Perubahan di `erp_stock_core::ledger` (rate masuk = rate keluar + biaya per unit) |
| STK-05-003 Item Standard Cost, STK-09-015 | dikerjakan | `erp_stock::standard_cost` dan `erp_stock_core::ledger::standard_rate`: validasi, revaluasi lewat Stock Reconciliation, pembatalan, larangan entri sebelum revaluasi, stok senilai rate standar, PPV di Purchase Receipt dan Material Receipt, varians produksi di Repack/Manufacture, Reconciliation membuat rate baru, `get_standard_cost_items`. Belum: akun varians di GL Purchase Invoice, bundle serial/batch tidak diberi nilai standar |
| STK-04-002 manufacturing.py | dikerjakan | Repack/Manufacture tanpa BOM dan Work Order: `validate_finished_goods`, `validate_repack_entry`. Belum: sisanya (BOM, Work Order, Job Card) |
| STK-04-038 gl_composer Stock Entry | dikerjakan | Biaya tambahan dan varians Standard Cost. Belum: entri Landed Cost Voucher khusus Stock Entry |
| STK-04-007 material_transfer.py | dikerjakan | Gudang transit (`add_to_transit`, penerimaan dari entri keluar, `transferred_qty`/`per_transferred`, status transfer Material Request). Belum: Transfer for Manufacture, Work Order, subcontracting, inventory dimension |
| STK-04-016 validation.py SABB | dikerjakan | `bundle::SerialAndBatchBundle::validate` dan `link`: serial/batch wajib, kepemilikan item, duplikat, bundle dipakai voucher lain, item/gudang/arah/qty. Belum: transaksi masa depan, status serial |
| STK-04-023 creation.py, STK-04-034 bundle_entries.py | dikerjakan | `bundle::attach` (salin transfer, pilih otomatis, batch dan nomor seri baru), `entries_of`, `sabb_api`. Belum: paket ganda untuk retur sebagian, reservasi |
| STK-04-024 availability/batches, STK-04-029 availability/serial_nos | dikerjakan | `bundle::{available_batches,available_serials}`, pilih FIFO/LIFO/kedaluwarsa, batch nonaktif/kedaluwarsa dilewati. Belum: konflik reservasi, POS, nomor seri lama di SLE |
| STK-04-027 valuation.py, STK-04-035 valuation service | dikerjakan | `bundle::Running` (rata-rata per batch, rate per nomor seri), rate kaki transfer. Belum: benih dari Stock Closing Balance, subcontracting, transit |
| STK-04-043 batch_stock.py | dikerjakan | Penolakan stok batch negatif (`BatchNegativeStockError`) dengan izin per setting/batch. Belum: cek batch pada transaksi masa depan |
| STK-04-049 serial_batch_identity.py | dikerjakan | `batch::Identity`: cari, unik per item, resolve. Belum: resolve massal dan peta nomor |
| STK-04-057 batch_qty.py, STK-04-058 serial_no_status.py | dikerjakan | `bundle::update_masters`: qty batch, gudang/status/pelanggan/garansi nomor seri; `update_batch_qty`. Belum: `set_batch_no_in_serial_nos`, status dari Stock Reconciliation |
| STK-04-017 ledger_posting.py, STK-04-044 stock_ledger_service.py | dikerjakan | `erp_stock::tracking::attach_bundles`, `ledger::make_sl_entries`, repost voucher. Belum: ledger lama tanpa bundle, inventory dimension |
| STK-04-033 stock_balance.py | dikerjakan | `bin_qty` (reserved dan ordered), `material_request::indented_qty`, hitung ulang Bin. Belum: planned dan subcontracting, `set_stock_balance_as_per_serial_no` |
| STK-04-037 base_stock_gl_composer.py | dikerjakan | Diport modul lain di `erp_transactions::stock_gl`, dipakai semua dokumen stok di sini |
| STK-04-064 material_receipt_issue.py | dikerjakan | Gudang default dan wajib per purpose di `stock_entry`. Belum: ambil item dari BOM/Work Order |
| STK-04-011 serial_batch.py Stock Entry | dikerjakan | Endpoint batch kedaluwarsa dan pemetaan FG (`picking_api`, STK-09-037). Belum: bundle otomatis dari BOM/Work Order |
| STK-04-013 serial_batch_bundle_service.py, STK-04-026 validation service, STK-04-039 voucher_link.py | dikerjakan | `tracking::attach_bundles` dan `bundle::{attach,link}`: bundle per baris (dari field lama atau pilih otomatis), salin untuk transfer dan retur, validasi item/gudang/qty. Belum: packed item, baris rejected, cek batch terpakai voucher lain, hapus batch otomatis saat batal |
| STK-04-022 availability/reservations.py | dikerjakan | Cadangan serial/batch di `stock_reservation`. Belum: POS, konflik lintas gudang saat memilih batch |
| STK-04-060 stock_entry_base.py | dikerjakan | Gudang default dan validasi per purpose di `stock_entry`. Belum: metode berbasis BOM/Work Order |
| STK-04-065 utilitas kecil | dikerjakan | Belum diport: `entry_update`, data dashboard form (metadata UI), patch index SLE (index dibuat skema) |
| STK-04-008, STK-04-010 billing_status DN dan PR | dikerjakan | `billed_amt`/`per_billed` langsung dari invoice diisi modul lain (`order_links::{SI_DN, PI_PR}`); status dan retur di `returns`. Belum: pembagian FIFO tagihan atas SO/PO, tagihan berdasarkan qty, kredit retur |
| STK-04-047 internal_transfer.py | dikerjakan | Delivery Note (`target_warehouse`) dan Purchase Receipt (`from_warehouse`) memindahkan stok pada nilai keluar, GL, urutan waktu, batas qty terima (`internal_transfer`, tes `internal_transfer_moves_stock_at_its_outgoing_value`). Belum: retur, packed item, sisi invoice |
| STK-06-001 make_inter_company_transaction | dikerjakan | Delivery Note ke Purchase Receipt (`mappers::make_inter_company_purchase_receipt`). Belum: arah sebaliknya, alamat dan pajak pihak lawan |
| STK-04-045 future_transactions.py | dikerjakan | Transaksi mundur dan pembatalan ditolak bila nomor seri sudah bergerak sesudahnya (`bundle::check_future_entries`, tes `serial_moved_later_blocks_backdating_and_cancel`). Belum: batch terhadap Stock Reconciliation batch |
| STK-04-063 return_charges.py | dikerjakan | Retur Purchase Receipt membawa bagian biaya valuasi Actual sesuai stok yang dikembalikan (`returns::set_returned_valuation_charges`, tes `partial_purchase_return_takes_back_its_share_of_valuation_charges`). Belum: qty ditolak |

## Sambungan ke mesin transaksi

| Tugas | Status | Catatan |
|---|---|---|
| STK-05-008 Purchase Receipt | dikerjakan | Nilai bawaan pihak/item dan Pricing Rule (bila Supplier ada), pajak dan diskon, `update_valuation_rate`, GL dari `purchase_receipt_gl` (persediaan, RBNB, pajak valuasi, selisih, beban pembelian), Quality Inspection wajib, repost GL. Belum: retur, barang ditolak, subkontrak, transfer internal, aset, akuntansi provisional, landed cost, serial/batch. |
| STK-05-001 Delivery Note | dikerjakan | Seperti di atas untuk penjualan, plus komisi dan tim sales; GL memakai `erp_transactions::stock_gl`. Belum: retur, transfer internal, product bundle, serial/batch. |
| STK-05-014 Stock Entry | dikerjakan | GL memakai `stock_gl`, cek tahun buku, Quality Inspection wajib. |
| STK-05-016 Stock Reconciliation | dikerjakan | GL memakai `stock_gl`, item dari customer bernilai nol. |

## Tambahan sesudah penggabungan main

| Tugas | Status | Catatan |
|---|---|---|
| STK-05-011 Serial and Batch Bundle | dikerjakan | `erp_stock_core::bundle`: pembuatan bundle dari baris transaksi, pemilihan batch/serial otomatis, valuasi batch (rata-rata) dan serial (rate sendiri), master Serial No dan qty Batch. Tes `erp_stock/tests/serial_batch.rs`. Belum: Stock Reconciliation untuk item batch/serial; gudang non batch-wise memakai rate gudang. |
| STK-02-002 Bin | dikerjakan | `reserved_qty` dan `ordered_qty` dari Sales Order dan Purchase Order. Belum: status Close/Hold lewat `set_value` tidak menyegarkan Bin. |
| STK-05-006 Packing Slip | dikerjakan | Validasi, `packed_qty` Delivery Note, nomor paket, berat. Tes `tests/packing_slip.rs`. |
| STK-05-004 Landed Cost Voucher | dikerjakan | Distribusi biaya (golden 400 kasus, `tools/golden/landed_cost.py`), penilaian ulang Purchase Receipt, repost, GL beban. Pesan commit `b8654f7` salah menyebut STK-05-002. Belum: Purchase Invoice/Stock Entry/subkontrak sebagai sumber, aset. |
| STK-06-002 sampai STK-06-015 | dikerjakan | `erp_stock::mappers`, 14 method whitelist (`source_name`). Sebagian diuji di `tests/packing_slip.rs`. Belum: `target_doc`, `filtered_children`, payment terms, saringan nomor seri yang diretur. STK-06-001 (antar company) belum. |
| STK-07-023, 034, 035, 036 | dikerjakan | Laporan Report Builder (`reports::lists`). |
| STK-07-004, 006, 019, 033, 048, 049, 052, 053 | dikerjakan | `reports::inventory`. Batch-Wise Balance History dan Serial No Ledger memakai Serial and Batch Entry saja (tanpa data lama di SLE dan Stock Closing). Diuji: 006, 033, 035, 048. Belum diuji: 004, 019, 023, 034, 036, 049, 052, 053. |
| STK-05-012 Shipment, STK-09-034 | dikerjakan | `erp_stock::shipment`: validasi berat dan nilai, status, endpoint alamat/kontak. Tes `tests/logistics.rs`. |
| STK-05-002 Delivery Trip, STK-09-010 | dikerjakan | `erp_stock::delivery_trip`: validasi, status, field Delivery Note, 3 dari 5 endpoint. Belum: `process_route` (Google Maps), `notify_customers` (email). Tes `tests/logistics.rs`. |
| STK-08-004, STK-04-025 reorder | dikerjakan | `erp_stock::reorder`: job harian membuat Material Request; galat dicatat di Error Log. Belum: email pemberitahuan. Tes `tests/logistics.rs`. |
| STK-08-006, STK-08-007 Company Restriction | dikerjakan | `erp_stock::company_restriction`: hook validasi transaksi dan master. Tes `tests/logistics.rs`. |
| STK-08-003 job status pemeliharaan Serial No | dikerjakan | Sudah ada sejak STK-02-017. |
| STK-07-045 Stock Ledger Invariant Check | dikerjakan | `reports::integrity`, golden 150 kasus vs Python (`tools/golden/invariant_check.py`). Belum: aksi Repost Item Valuation. |
| STK-07-012, 015, 044, 046, 051 | dikerjakan | `reports::integrity`. 012, 044, 046, 051 baru diuji pada ledger yang benar (hasil kosong); 015 belum diuji. Belum: aksi perbaikan (`fix_uncancelled_entries` dkk). |
| STK-07-001, 016, 017, 018, 022, 024, 025, 026, 027, 028, 031 | dikerjakan | `reports::movement`, `pricing`, `replenishment`; diuji di `tests/report_lists.rs`. Belum: label ID serial/batch (`prepare_serial_batch_report`). |

## Catatan untuk sesi utama

- Permintaan untuk `erp_selling`: saat submit Sales Order dengan `reserve_stock`, panggil
  `erp_stock::stock_reservation::reserve_for_sales_order`; saat cancel/close panggil `cancel_reservations`.
- Permintaan untuk `erp_transactions`: (1) `apply::calculate_value` belum menulis `item_wise_tax_details`, sehingga
  pajak valuasi yang dibagi per item (On Item Quantity) ditolak di Purchase Receipt; (2) `stock_gl::gl_dict` dibuat
  publik, supaya composer Purchase Receipt tidak membangun GL Entry sendiri.

- DocType `Company Restriction` (tabel anak `Item.allowed_companies`, modul Stock) ada di crate `erp_party`, sehingga
  tes `erp_stock_core` memuat JSON-nya dari `crates/erp_party/doctypes/`. Sebaiknya dipindah ke `erp_stock_core`
  (perlu `tools/gen_docs.py`/data, tidak saya ubah).
- CI PostgreSQL: mohon commit `6a14536` (`frappe_core`, skema tes bertahap) dibawa ke `main`; sesudah itu branch ini
  perlu `git merge origin/main` dan jalankan ulang CI.
