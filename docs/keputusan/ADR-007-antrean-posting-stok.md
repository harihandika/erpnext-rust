# ADR-007: Antrean submit stok yang memakai saldo Bin yang sama

**Status:** usulan 31 Des 2026, menunggu keputusan pemilik. Belum ada perubahan perilaku.

## Masalah yang hendak diukur

Pada [uji beban 52239255044](https://github.com/harihandika/erpnext-rust/actions/runs/52239255044), 16 pengguna
mengeluarkan satu item dari gudang yang sama. Rust menyelesaikan 17,7 siklus/detik (2,5 kali Python). p95 submit
yang berhasil 2.021 ms. Ada 50 galat di seluruh langkah selama tiga putaran. Target awal p95 di bawah 300 ms.

`frappe_http::attempt` menjalankan PUT dalam `Ctx::transaction_with`. `resource::update` memuat draf sebelum
`document::save` mengunci induk dan memeriksa `modified`. Dua draf berbeda bebas lewat. `StockEntry::post_stock`
memproses gudang asal lalu tujuan. Dalam `erp_stock_core::ledger`, `recompute` baru memanggil `update_bin`
setelah menghitung saldo. Bila terjadi konflik, `frappe_http::run` mengulangi permintaan hingga 20 percobaan.

`PgStore::connect_site` memakai [REPEATABLE READ](https://www.postgresql.org/docs/18/transaction-iso.html#XACT-REPEATABLE-READ).
Pembacaan draf sudah menentukan snapshot. Menunggu kunci di `on_submit` tidak menyegarkan snapshot itu.
`SELECT pg_advisory_xact_lock(...)` di awal transaksi juga bisa mengambil snapshot sebelum selesai menunggu.
Karena itu, bila memakai antrean, tunggu **sebelum transaksi posting dimulai**.

## Pilihan pemilik

| Opsi | Cakupan | Biaya dan risiko |
|---|---|---|
| A. Pertahankan pengulangan sekarang | Semua jalur yang sudah ada | Tanpa biaya persiapan tambahan. Transaksi yang kalah mengulang pekerjaan. |
| B. Kunci per `(site, item, gudang)` di proses Rust | Satu proses | Dapat melepas koneksi selama menunggu. Perlu membersihkan kunci yang tak dipakai. Proses lain masih bisa berkonflik. |
| C. [Advisory lock tingkat sesi](https://www.postgresql.org/docs/18/explicit-locking.html#ADVISORY-LOCKS) PostgreSQL | Semua proses Rust yang memakai aturan kunci yang sama | Setiap penunggu memegang koneksi. Harus memakai sesi fisik yang sama sampai kunci dilepas. Python tidak otomatis ikut. |

**Saran eksperimen:** coba B dahulu pada PUT submit Stock Entry di satu proses seperti bench sekarang. Ini mengukur
berapa banyak waktu yang bisa dihemat dengan mengurangi pengulangan. Bila harus mencakup beberapa proses sejak
awal, pertimbangkan C. Keduanya dapat memakai kunci per item saja untuk menyederhanakan transfer, dengan biaya
semua gudang untuk item itu ikut menunggu. Minta persetujuan atas cakupan, batas tunggu dan respons saat waktu habis.

## Syarat bila memilih B atau C

1. Autentikasi dan cek izin sebelum persiapan. PUT dari `tools/bench/load.py` hanya membawa `{"docstatus": 1}`.
   Baca draf dan anaknya, gabungkan perubahan PUT termasuk penggantian `items`, dan tentukan gudang efektif dengan
   aturan `StockEntry::set_warehouses`. Akhiri transaksi persiapan sebelum menunggu.
2. Kumpulkan semua pasangan dari `s_warehouse` dan `t_warehouse` efektif. Hilangkan duplikat dan urutkan kunci
   sebelum mengambilnya agar transfer berlawanan arah menunggu dalam urutan yang sama. Untuk C gunakan ID stabil
   antarpeladen dan urutkan ID aktual. Aturan gudang di modul stok, mekanisme kunci database di `frappe_core`.
3. Setelah semua kunci didapat, mulai transaksi baru, baca ulang draf, cek izin, `modified`, status, dan pasangan.
   Tolak versi klien yang kedaluwarsa. Bila daftar kunci berubah, batalkan transaksi dan lepas semua kunci sebelum
   mengulang persiapan. Gunakan satu batas waktu kumulatif; waktu tunggu habis tidak memicu 20 pengulangan baru.
4. Tahan kunci sampai transaksi terluar commit atau rollback. Tangani kegagalan di tengah pengambilan kunci,
   pembatalan dan panic. Untuk C, `PooledStore::drop` saat ini melakukan rollback yang tidak melepas kunci sesi.
   Lepas semua kunci sebelum koneksi masuk pool; buang koneksi jika pelepasan tidak bisa dipastikan.
5. Pertahankan penulisan Bin dan pengulangan konflik database. `update_dependants` bisa memicu repost ke gudang
   lain. Cancel, dokumen lain, worker, dan Python masih bisa menulis saldo yang sama.

## Bukti yang diperlukan

- Bandingkan 1, 4, dan 16 pengguna, tiga putaran, data dan mesin sebanding. Sertakan kontrol item/gudang berbeda
  dan dua proses Rust. Catat siklus sukses/detik, p50/p95/p99 submit termasuk waktu antre, galat per langkah,
  jumlah percobaan, batas waktu terlampaui, waktu tunggu koneksi, CPU dan memori.
- Uji pembentukan Bin pertama, transfer dua arah, beberapa item dengan urutan berbeda, perubahan draf saat
  menunggu, submit ganda, posting mundur, rollback, timeout dan pemakaian ulang koneksi tanpa sisa kunci.
- Jumlah entri harus sesuai submit sukses. Periksa saldo berjalan, Bin, valuasi, dan GL terhadap Python. Hasil
  uji banding harus 0 GAGAL. Nilai gerbang [fase 0](../GRAND-PLAN.md) sesudah pengukuran.

Pembuatan draf memakai `tabSeries`. Antrean submit tidak menyelesaikan perebutan nomor seri. Keputusan itu terpisah.
