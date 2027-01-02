# Stock Balance dan Stock Ledger ketika banyak entri lolos filter

2 Jan 2027. Cabang `uji-laporan-data-besar`, dari `main` `41c77c4`. Butir pertama HANDOVER 3.3. Hanya alat ukur yang
berubah; kode laporan belum.

## Hasil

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
