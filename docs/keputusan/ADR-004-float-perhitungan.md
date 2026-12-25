# ADR-004: Pajak dan total dihitung dengan `f64` seperti Python

**Status:** diusulkan (dibuat saat kerja otomatis 22 Des 2026, menunggu tinjauan pemilik)

## Konteks

`calculate_taxes_and_totals` ERPNext menghitung dengan `float` Python dan pembulatan `rounded()` Frappe. Menurut
[ADR-001](ADR-001-database.md), Rust dan Python menulis ke database yang sama selama transisi. Dokumen yang
dihitung Rust lalu disimpan ulang Python (atau sebaliknya) harus menghasilkan angka yang sama; beda satu sen
muncul sebagai perubahan nilai, selisih GL, atau penolakan validasi.

Konvensi sebelumnya (FRM-02-005) memakai `rust_decimal` untuk uang. `Decimal` lebih tepat secara matematis,
tetapi hasilnya tidak selalu sama dengan Python pada nilai seri atau pembagian berulang.

## Keputusan

- Mesin yang hasilnya harus identik dengan Python (`erp_transactions::taxes_and_totals`) memakai `f64` dengan
  `frappe_core::float` (`rounded`, `remainder`, dan `sum` persis Python).
- Kesamaan dijaga golden test yang menjalankan kode Python asli (`tools/golden/`): pembulatan sama bit per bit,
  dan puluhan ribu dokumen acak sama di semua field.
- Selain itu tetap `Decimal` (`frappe_core::num`).

## Alternatif yang dipertimbangkan

Ukuran utamanya: selama database dipakai bersama, hasil Rust harus sama dengan Python.

| | Alternatif | Sama dengan Python | Ketepatan desimal | Biaya | Catatan |
|---|---|---|---|---|---|
| A | `f64` dengan pembulatan Python (sekarang) | Ya, diuji golden test | Sama dengan ERPNext | Tidak ada | Galat biner ikut terbawa |
| B | `rust_decimal` di semua perhitungan sekarang | Tidak pada nilai seri dan pembagian berulang | Tinggi | Besar, mesin ditulis ulang | Selisih sen antara dokumen Rust dan Python |
| C | Integer (satuan terkecil atau fixed point) | Tidak, alasan sama dengan B | Tinggi | Besar | Presisi berbeda per mata uang, qty, dan rate |
| D | Tipe angka generik (trait): `f64` sekarang, `Decimal` nanti | Ya selama memakai `f64` | Bisa diganti | Sedang | Semua kode hitung jadi generik, lebih sulit dibaca |
| E | A, ditambah pembulatan ke presisi field dan cek seimbang debit = kredit di batas GL | Ya, bila mengikuti cara Python | Galat tidak menumpuk di ledger | Kecil | Perlu diperiksa jalur mana yang belum membulatkan |

**Saran:** E. Python sudah membulatkan dan menyeimbangkan peta GL, jadi bagian ini berupa pemeriksaan, bukan aturan
baru yang mengubah angka. Pindah ke `Decimal` (B) dilakukan setelah Python dimatikan.

`f64` sudah dipakai jauh di luar `taxes_and_totals`, terutama di `erp_accounts`, `erp_stock`, dan
`erp_transactions`. Kalimat "selain itu tetap `Decimal`" di atas tidak lagi menggambarkan kode. Makin lama ditunda,
makin mahal pindah ke `Decimal`.

## Akibat

- Konversi `Decimal` <-> `f64` terjadi di batas antara dokumen dan mesin.
- Setelah Python dimatikan, perpindahan ke `Decimal` bisa dipertimbangkan lagi; golden test akan menunjukkan
  persis field mana yang berubah.
