# Autentikasi token API User setelah Frappe PR #50024

Branch `auth-token-frappe`, dari `main` `8ce9d6d`. Tugas `FRM-05-001` tetap berstatus selesai.

## Penyebab 401

Sejak [PR #50024](https://github.com/frappe/frappe/pull/50024), Frappe menyimpan `api_secret` User sebagai
HMAC-SHA256 di `__Auth` dengan `encrypted = 0`. Sebelum perbaikan, Rust hanya mencari baris Fernet
(`encrypted = 1`). Di bench, Python menerima token buatan `generate_keys`, tetapi Rust mengembalikan
`401 {"exc_type":"AuthenticationError"}` untuk `GET /api/resource/Quality%20Goal` dengan token yang sama.

## Perubahan

- `crates/frappe_core/src/auth.rs` memeriksa `Store::password_hash` untuk `User.api_secret`. Kuncinya byte UTF-8
  dari teks `encryption_key` situs, termasuk padding. Hasil hex huruf kecil dibandingkan dengan `same_secret`,
  mengikuti [implementasi Python](https://github.com/frappe/frappe/blob/0edf273d007d9172ddb559c38079b4c13c2aa124/frappe/utils/password.py#L122-L149).
- Jalur Fernet tetap tersedia untuk situs lama **hanya jika baris hash tidak ada**. Hash kosong, rusak, atau
  berbeda ditolak. Rust tidak memigrasikan atau menulis ulang secret; migrasi tetap dilakukan oleh Frappe.
- `bench.yml` mengunci Frappe ke `0edf273d007d9172ddb559c38079b4c13c2aa124` dan memeriksa HEAD sesudah
  `pilot -b frappe-bench init`. Acuan ERPNext tetap `d3b730007`. Pilot masih diambil dari rilis terbaru.

PR #50024 juga di-backport ke `version-16` (`f224552689`) dan `version-15` (`98ae16ad87`) pada 28 Des 2026, tanpa
fallback Fernet. Jadi "situs lama" berarti situs yang Frappe-nya belum diperbarui atau belum `bench migrate`.

## Keputusan dan perubahan 2 Jan 2027

[Review 1 Jan](review-pr1-auth-token-frappe.md): setuju dengan catatan, tanpa temuan BLOKIR.

- **Keputusan pemilik (pilihan A): fallback Fernet dipertahankan.** Token yang sama bisa 200 di Rust dan 401 di Python
  dalam tiga keadaan yang ditulis di [HANDOVER](../HANDOVER.md) bagian 9. Membatasi fallback lewat `tabPatch Log`
  tidak dipilih: bila migrate belum jalan atau backup lama baru dipulihkan, patch-nya memang belum tercatat, jadi
  bedanya tetap ada. Fallback dihapus bila versi target sudah pasti memakai hash.
- Di jalur hash, `encryption_key` yang tidak ada atau kosong dijawab 401 tanpa pesan, bukan 417 dengan pesan
  konfigurasi. Jalur Fernet tetap 417. Beda yang tersisa: dengan `encryption_key` `""`, Python memakai teks kosong
  sebagai kunci HMAC sehingga hash bisa cocok; Rust menolak.
- Tes ditambah untuk `encryption_key` kosong dan yang bukan format Fernet di jalur hash. Komentar
  `validate_api_key_secret` menjelaskan urutan hash lalu Fernet.
- Belum dikerjakan: prosedur menaikkan `FRAPPE_COMMIT` dan run terjadwal ke Frappe `develop` (temuan 3).

Bukti di bawah berasal dari sebelum perubahan 2 Jan. Untuk commit sesudahnya, lihat `gh pr checks 1`.

## Cara memeriksa

1. Jalankan CI lewat push ke cabang fitur. `api_auth.rs` memakai vektor dari Python, memeriksa `token` dan
   `Basic`, pengguna nonaktif, secret salah atau hilang, dan kunci situs salah atau hilang. Kasus kedua format
   hadir bersamaan memakai `MemoryStore` karena PostgreSQL menyimpan satu baris per `(doctype, name, fieldname)`.
2. `resource_http.rs` memanggil router Rust: token valid harus memberi 200 dengan `data` berupa daftar, secret
   salah harus memberi 401 `AuthenticationError`. Kasus Fernet yang sudah ada tetap dijalankan.
3. Jalankan `gh workflow run bench.yml --repo harihandika/erpnext-rust --ref auth-token-frappe`. Periksa
   `Frappe HEAD`, `list Quality Goal oleh Rust`, scheduler, dan alur beli-jual sampai pembatalan. Cek
   `token API sampai ke Python` saja hanya menguji penerusan ke Python.

## Bukti sebelum perbaikan

Pada `54a9b9a`, [CI 52884645249](https://github.com/harihandika/erpnext-rust/actions/runs/52884645249) gagal
di tiga tes baru: `token_and_basic_auth_with_python_hash`, `invalid_hash_never_falls_back_to_fernet` dan
`api_token_with_python_hash`. [Bench 52884820070](https://github.com/harihandika/erpnext-rust/actions/runs/52884820070)
memastikan SHA Frappe sesuai dan mengulang 32 kegagalan: 9 di API dan 23 di alur beli-jual.

## Bukti sesudah perbaikan

Pada `1ba30e3`, [CI 52886385437](https://github.com/harihandika/erpnext-rust/actions/runs/52886385437) lulus
format, Clippy dan kedua langkah tes (memori dan PostgreSQL 18). Masing-masing mencatat 554 lulus, 0 gagal,
5 contoh dokumentasi diabaikan. Ketiga tes regresi di atas lulus di kedua langkah.

[Bench 52886487972](https://github.com/harihandika/erpnext-rust/actions/runs/52886487972)
memakai SHA Frappe yang sama. Lulus 34 pemeriksaan API dan 121 pemeriksaan alur beli-jual, **0 GAGAL**.
Scheduler juga lulus. Catatan `old_parent` tetap ada. Uji beban tidak dijalankan.

```text
Frappe HEAD: 0edf273d007d9172ddb559c38079b4c13c2aa124
ok    token API sampai ke Python
ok    list Quality Goal oleh Rust
ok    list tanpa login
```

`git diff --exit-code 54a9b9a 1ba30e3 -- ':(glob)crates/*/tests/**' .github/workflows tools/bench` selesai
dengan kode 0: kedua pengukuran menggunakan tes dan workflow yang sama.
