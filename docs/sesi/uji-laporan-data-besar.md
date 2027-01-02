# Stock Balance dan Stock Ledger ketika banyak entri lolos filter

2 Jan 2027. Cabang `uji-laporan-data-besar`, dari `main` `41c77c4`. Butir pertama HANDOVER 3.3. Hanya alat ukur yang
berubah; kode laporan belum.

## Sesudah perbaikan (cabang `percepat-laporan-stok`, `2877dc4`)

Voucher pembukaan dibaca dengan satu query per jenis dokumen, saldo awal Stock Ledger dipilih di database
(`StoreQuery::distinct_on`), dan hanya kolom yang dipakai yang dibaca (`StoreQuery::columns`).
[Bench 53290809103](https://github.com/harihandika/erpnext-rust/actions/runs/53290809103): 166 ok, 0 GAGAL. Median 5 kali, ms:

| Kasus (10.001 entri lolos filter) | Python | Rust sebelum | Rust sesudah |
|---|---:|---:|---:|
| Stock Balance, saldo awal | 63,78 | 277,91 | 102,48 |
| Stock Ledger, saldo awal | 12,13 | 247,50 | 2,96 |
| Stock Balance, entri dalam periode | 105,54 | 4.671,62 | 104,65 |
| Stock Ledger, entri dalam periode | 185,22 | 316,82 | 154,22 |
| Stock Balance, tanpa filter item dan gudang | 100,61 | 4.690,02 | 102,15 |

"Rust sebelum" berasal dari runner lain (53288252250). Saldo awal Stock Balance masih lebih lambat dari Python.
CI: tes saja (`39e1654`, run 53290552361) 3 gagal seperti yang diharapkan; perbaikan (`2877dc4`, run 53290797763) 570 lulus,
0 gagal di memori dan PostgreSQL. Bench 1 juta entri: lihat `gh run list --workflow bench.yml --branch percepat-laporan-stok`.

## Hasil sebelum perbaikan

[Bench 53288252250](https://github.com/harihandika/erpnext-rust/actions/runs/53288252250) di `49584cb`: 166 ok, 0 GAGAL.
[CI 53288242269](https://github.com/harihandika/erpnext-rust/actions/runs/53288242269): memori dan PostgreSQL masing-masing
566 lulus, 0 gagal. Isi semua laporan sama persis dengan Python. Median 5 kali, dalam milidetik:

| Kasus | Baris hasil | Python | Rust |
|---|---:|---:|---:|
| Stock Balance, 10.000 entri item **lain** (tidak lolos filter) | 2 | 12,47 | 3,93 |
| Stock Ledger, 10.000 entri item **lain** (tidak lolos filter) | 3 | 11,57 | 4,16 |
| Stock Balance, saldo awal dari 10.001 entri | 2 | 92,36 | 277,91 |
| Stock Ledger, saldo awal dari 10.001 entri | 1 | 17,24 | 247,50 |
| Stock Balance, 10.001 entri dalam periode | 2 | 138,50 | **4.671,62** |
| Stock Ledger, 10.001 entri dalam periode | 10.002 | 225,34 | 316,82 |
| Stock Balance tanpa filter item dan gudang, 10.003 entri | 3 | 136,21 | **4.690,02** |

Jadi keunggulan Rust hanya berlaku untuk laporan dengan sedikit entri relevan. Saat 10.000 entri lolos filter, Rust kalah
di semua kasus: sekitar 34 kali lebih lambat pada Stock Balance dengan banyak voucher dalam periode.

## Penyebab

- **Satu query per voucher** (dari kode): `is_opening` di `crates/erp_stock/src/reports/stock_balance.rs` memanggil
  `store::get` untuk setiap Stock Entry atau Stock Reconciliation unik dalam periode. Python mengambil semua voucher
  pembukaan dengan satu query gabungan (`get_opening_vouchers`). Entri sebelum `from_date` tidak diperiksa,
  sehingga kasus saldo awal tidak terkena. Fungsi ini juga dipakai Serial and Batch Wise Stock Balance.
- **Semua baris dan kolom dimuat** (dugaan, belum diprofil): saldo awal Stock Ledger di Python mengambil baris terakhir
  per item dan gudang di SQL (`RowNumber`), sedangkan Rust memuat seluruh riwayat relevan lalu memilihnya.

## Batas hasil

- Riwayat uji tidak punya dokumen Stock Entry, jadi pencarian per voucher di data nyata bisa lebih mahal.
- Kasus tanpa filter hanya memuat sedikit item; yang diuji banyaknya entri, bukan banyaknya item.
- 1 juta entri (`-f large_stock=true`) belum dijalankan untuk kasus baru. Jalankan sesudah perbaikan; perkiraan kasar
  puncak memori Rust beberapa GB karena semua kolom entri dimuat.

## Cara mengulang

```powershell
gh workflow run bench.yml --repo harihandika/erpnext-rust --ref uji-laporan-data-besar
```

Cari langkah `Stock Balance dan Stock Ledger Rust vs Python` di log.
