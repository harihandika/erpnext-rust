# Usulan antrean posting stok

Cabang `usulan-antrean-stok` dari `8ce9d6d`, 31 Des 2026. [ADR-007](../keputusan/ADR-007-antrean-posting-stok.md)
merangkum pilihan pemilik untuk fase 0. Nomor 006 dicadangkan untuk teknologi UI dalam GRAND-PLAN.

Penelusuran memakai jalur PUT `docstatus=1` di `tools/bench/load.py`, mulai dari `frappe_http::attempt`,
`resource::update` dan `document::save` sampai `StockEntry::post_stock` dan `ledger::update_bin`. Kasus yang perlu
dijaga mencakup draf berubah saat menunggu dan transfer berlawanan arah. Aturan pelepasan kunci merujuk ke
`PooledStore::drop` dan dokumentasi PostgreSQL 18 yang ditautkan di ADR.

Tidak ada kode transaksi yang berubah dan tidak ada tugas yang berganti status. Pengaruh antrean terhadap p95
belum diukur. Tunggu pemilik memilih opsi dan batas tunggu sebelum membuat eksperimen.
