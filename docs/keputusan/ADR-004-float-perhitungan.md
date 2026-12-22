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

## Akibat

- Konversi `Decimal` <-> `f64` terjadi di batas antara dokumen dan mesin.
- Setelah Python dimatikan, perpindahan ke `Decimal` bisa dipertimbangkan lagi; golden test akan menunjukkan
  persis field mana yang berubah.
