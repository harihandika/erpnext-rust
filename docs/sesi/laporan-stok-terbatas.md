# Stock Balance dan Stock Ledger: batasi riwayat yang dikirim PostgreSQL

31 Des 2026. Cabang `laporan-stok-terbatas`, dari `main` `8ce9d6d`. Tugas STK-07-042 dan STK-07-043.

## Apa yang berubah

Sebelumnya kedua laporan meminta semua Stock Ledger Entry dengan `is_cancelled = 0`, lalu menyaring di Rust.
Sekarang `erp_stock::reports` mengirim kondisi lewat `Store::query` sebelum membaca baris hasil.

- **Stock Balance:** saring status, perusahaan, item, subtree dan tipe gudang, serta `posting_date <= to_date`.
  Entri sebelum `from_date` tetap diperlukan untuk saldo awal dan selisih opname. Filter grup item dan merek
  masih memeriksa data Item di Rust.
- **Stock Ledger:** terapkan batas `posting_datetime` dari pukul 00:00 sampai 23:59:59.999999, item, gudang yang
  diizinkan, perusahaan, proyek dan voucher. Deteksi `Opening Stock` pada tanggal awal mendahului tiga filter
  terakhir. Saldo awal menjumlahkan saldo terakhir tiap pasangan item dan gudang menurut `posting_datetime`,
  `creation`, lalu `name`. Untuk opname, saldo sebelumnya harus mendahului pasangan waktu posting dan `creation`.
- `StoreQuery::find_order` mempertahankan urutan `find` bila waktu posting dan `creation` sama. PostgreSQL
  mengurutkan hasil `idx::text` lalu `name`; di memori `idx` numerik yang hilang dianggap nol. Urutan eksplisit
  tetap didahulukan. `query::count` tetap tanpa `ORDER BY`.
- Setiap nama item dan gudang dikirim sekali. Daftar kosong hasil penyaringan tidak meloloskan baris.
  Di `PgStore`, `IN` dengan lebih dari 30.000 teks pada `varchar` atau `text` memakai satu parameter JSON
  (`json_array_elements_text`). Dua daftar besar tetap dapat disaring tanpa melewati 65.535 parameter.
- Tanggal filter dan entri tanpa tanggal mengikuti Python sejak 2 Jan 2027 (lihat di bawah).

## Perubahan 2 Jan 2027 sesudah review

Tiga agent independen meninjau `e4a3f3a`: setuju dengan catatan, tanpa temuan yang memblokir.

- **Tanggal filter:** `from_date` dan `to_date` dinormalkan ke `YYYY-MM-DD` sebelum dipakai, seperti `getdate`. Bulan dan
  hari boleh tanpa nol di depan, jam diabaikan. Sebelumnya `to_date` berjam ditolak, dan `from_date` `2026-12-1`
  membuat penerimaan 5 Des terhitung sebagai saldo awal. Berlaku juga untuk Serial and Batch Wise Stock Balance dan
  Available Serial No, yang memakai fungsi yang sama.
- **Entri dengan tanggal NULL** tidak lagi ikut saldo, seperti SQL Python.
- **Tes:** baris penjaga `LUAR-*` juga ada sebelum tanggal awal dan di sekitar opname, sehingga bacaan saldo awal dan
  saldo sebelum opname ikut dijaga. Urutan sisip pada tes urutan dibalik supaya query tanpa `order by` ketahuan.

| Run | Hasil |
|---|---|
| [53279700637](https://github.com/harihandika/erpnext-rust/actions/runs/53279700637) `6c73505`, tes saja | Di memori 559 lulus, 2 gagal: `dates_are_read_like_python_getdate` dan `missing_posting_date_is_left_out_like_python` (saldo awal 3, seharusnya 0). Langkah PostgreSQL tidak jalan. |
| [53279819184](https://github.com/harihandika/erpnext-rust/actions/runs/53279819184) `1caac12`, perbaikan | Memori dan PostgreSQL masing-masing 561 lulus, 0 gagal, 5 diabaikan. |

Penjaga saldo awal dan opname serta tes urutan sudah lulus di kode sebelum perbaikan, karena optimasinya memang benar.
Bahwa tes itu gagal bila optimasinya dibatalkan belum dibuktikan dengan run tersendiri.

Belum dibandingkan dengan Python di bench: opname, `Opening Stock`, filter proyek dan voucher, subtree dan izin gudang.

## Bukti regresi

`crates/erp_stock/tests/report_stock_reads.rs` memakai view di skema PostgreSQL uji. Kolom `read_guard`
gagal dikonversi bila query mengembalikan entri `LUAR-*`. Kontrol yang memanggil `find` lama harus gagal.
Tes ini memeriksa baris yang dikirim ke Rust. Jumlah halaman yang dibaca dan penggunaan indeks tidak diukur.

| Run | Hasil |
|---|---|
| [52900915591](https://github.com/harihandika/erpnext-rust/actions/runs/52900915591) `cb29f12` | Kedua laporan gagal pada `LUAR-item`; saldo dan batas tanggal lulus. |
| [52903459442](https://github.com/harihandika/erpnext-rust/actions/runs/52903459442) `af273bc` | Tiga tes awal lulus sesudah filter dipindah. |
| [52904530300](https://github.com/harihandika/erpnext-rust/actions/runs/52904530300) `93617dc` | Tes tambahan menemukan `LUAR-item` pada daftar besar dan `Opname` mendahului `Masuk` saat kedua waktu sama di PostgreSQL. Izin gudang lulus. |
| [52904920846](https://github.com/harihandika/erpnext-rust/actions/runs/52904920846) `a938c4d` | Di memori, `idx` kosong membuat saldo opname 14; seharusnya 9. |
| [52906204312](https://github.com/harihandika/erpnext-rust/actions/runs/52906204312) `53f4cf9` | Tujuh tes lulus di PostgreSQL, empat di antaranya juga menguji memori. Termasuk 30.001 nama berulang dan 65.536 nama unik. |
| [52907849159](https://github.com/harihandika/erpnext-rust/actions/runs/52907849159) `75f6daf` | Pengurutan khusus laporan dan tes filter teks besar lulus. Masing-masing langkah tes: 559 lulus, 0 gagal, 5 diabaikan. |
| [52907949229](https://github.com/harihandika/erpnext-rust/actions/runs/52907949229) `bcff4e8` | Integrasi dengan autentikasi PR #1: masing-masing 562 lulus, 0 gagal, 5 diabaikan. |
| [52908970785](https://github.com/harihandika/erpnext-rust/actions/runs/52908970785) `463a852` | Tes kedelapan menambah tanggal posting NULL dan batas tanggal tidak valid. Memori dan PostgreSQL 18 masing-masing 560 lulus, 0 gagal, 5 diabaikan. |

`git diff --exit-code a938c4d 75f6daf -- crates/erp_stock/tests/report_stock_reads.rs` menghasilkan exit 0.
`crates/frappe_core/tests/query_api.rs` menambah tes 65.538 nilai, termasuk teks kosong, duplikat, koma, kutip,
backslash, baris baru dan Unicode, dengan dan tanpa urutan eksplisit. Tiga tes yang membutuhkan view PostgreSQL
keluar lebih awal saat `FRAPPE_TEST_PG_URL` tidak diatur. Tes `stock_balance_report`, `stock_ledger_report` dan
`serial_and_batch_reports` juga lulus pada kedua langkah CI.

## Cara mengukur

`frappe.desk.query_report.run` lewat HTTP masih diteruskan ke Python oleh `erpnext-server` dengan upstream.
Karena itu `tools/bench/stock_reports.py` memanggil mesin laporan Frappe dan contoh Rust
`crates/erpnext_server/examples/stock_reports.rs` secara langsung sebagai Administrator pada site PostgreSQL
yang sama. Durasi mencakup transaksi baca, tanpa memulai proses, menyiapkan koneksi dan mengirim HTTP.
Satu pemanasan lalu median lima pengukuran per laporan. Waktu dari runner berbeda dapat bervariasi.

Pengukuran 31 Des dilakukan sebelum PR #1 masuk `main`. Untuk menghindari 401, cabang `uji-laporan-stok` memuat perubahan autentikasi dari
[PR #1](https://github.com/harihandika/erpnext-rust/pull/1). Frappe `0edf273d00` dan ERPNext `d3b730007`
sama sebelum dan sesudah optimasi. Kode kedua laporan, akses PostgreSQL dan pembanding sama pada cabang
fitur dan integrasi. Verifikasi berikut menghasilkan exit 0:

```powershell
git diff --exit-code 75f6daf bcff4e8 -- crates/erp_stock crates/erpnext_server/examples tools/bench crates/frappe_core/src/pg.rs crates/frappe_core/src/query.rs crates/frappe_core/tests/query_api.rs
```

1. Terima 100.000 unit seharga 1.000 per unit dan keluarkan satu unit lewat Python.
2. Bandingkan dua baris Stock Balance (termasuk total) dan tiga baris Stock Ledger (saldo awal dan dua mutasi).
   Tambahkan riwayat **item lain** lewat `load.seed_history`, cek jumlahnya, lalu ulangi. Urutan, item, gudang,
   voucher dan angka harus sama antarbahasa, antarpengukuran, dan sebelum/sesudah penambahan riwayat.
3. Sejak `f5aa563`, pembanding juga memeriksa identitas SLE, `actual_qty`, `incoming_rate`, `in_out_rate`
   bila ada, `reserved_stock` serta hari berikutnya. Hari itu saldo awal dan akhir harus 99.999 unit bernilai
   99.999.000, tanpa mutasi. Sejak `75f6daf`, jumlah sampel dan label `'Opening'` juga diperiksa langsung.

```powershell
gh workflow run bench.yml --repo harihandika/erpnext-rust --ref laporan-stok-terbatas
gh workflow run bench.yml --repo harihandika/erpnext-rust --ref laporan-stok-terbatas -f large_stock=true
```

Jalankan bergantian. Workflow baru pada cabang yang sama membatalkan bench yang masih berjalan.

## Hasil ukur

Median dalam milidetik untuk periode mutasi. Setiap pasangan adalah waktu **tanpa / dengan** tambahan entri.

| Run | Entri item lain | Stock Balance Python | Stock Balance Rust | Stock Ledger Python | Stock Ledger Rust |
|---|---:|---:|---:|---:|---:|
| [52902073891](https://github.com/harihandika/erpnext-rust/actions/runs/52902073891) `38787c2`, sebelum | 10.000 | 11,61 / 12,69 | 4,52 / 223,47 | 11,82 / 11,35 | 3,82 / 378,03 |
| [52906458207](https://github.com/harihandika/erpnext-rust/actions/runs/52906458207) `64168be`, setelah perbaikan urutan | 10.000 | 11,64 / 12,97 | 4,12 / 3,92 | 12,56 / 11,69 | 4,19 / 4,04 |
| [52909191474](https://github.com/harihandika/erpnext-rust/actions/runs/52909191474) `bcff4e8` | 10.000 | 9,37 / 8,77 | 2,54 / 2,47 | 8,80 / 7,07 | 2,53 / 2,51 |
| [52908003640](https://github.com/harihandika/erpnext-rust/actions/runs/52908003640) `bcff4e8` | 1.000.000 | 7,20 / 9,08 | 2,58 / 2,60 | 7,37 / 9,34 | 2,66 / 2,58 |

Pada kedua run `bcff4e8`, keenam perbandingan lulus. Masing-masing juga lulus 34 cek API, 121 cek alur
beli-jual, dan scheduler. Catatan lama `old_parent` tetap ada. Pada hari tanpa mutasi, dengan satu juta entri
item lain, median Stock Balance adalah 1,87 ms (Rust) dan 9,03 ms (Python); Stock Ledger 2,51 ms dan 9,07 ms.

Perbandingan yang paling mudah diulang dalam satu run: tanpa dan dengan satu juta entri item lain, median
Rust berubah dari 2,58 menjadi 2,60 ms untuk Stock Balance dan 2,66 menjadi 2,58 ms untuk Stock Ledger.
Sebelum optimasi, tambahan 10.000 entri saja membuat waktu kedua laporan naik ke ratusan milidetik.

## Batas hasil

- Hanya dua mutasi item yang diminta. Laporan yang mencakup banyak item, riwayat panjang **item terpilih**, dan
  beban banyak pengguna perlu pengukuran terpisah. `MemoryStore::query` masih memuat tabel melalui `find`.
- STK-07-042 dan STK-07-043 tetap `dikerjakan`. Antara lain, Inventory Dimension belum didukung; Stock Balance
  belum menghitung reservasi nyata dan Stock Ledger belum memecah Serial and Batch Bundle.
- Tidak ada perubahan jalur HTTP, posting stok, antrean, atau nomor seri. Hasil ini belum memenuhi seluruh
  [gerbang fase 0](../GRAND-PLAN.md), terutama p95 submit stok serentak.
