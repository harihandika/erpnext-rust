# Serah terima: ERPNext ke Rust

**Diperbarui:** 31 Des 2026. Pembaca baru (orang atau AI apa pun): baca [APLIKASI.md](APLIKASI.md) (aplikasi ini apa,
konsep, arsitektur), lalu dokumen ini, lalu [GRAND-PLAN.md](GRAND-PLAN.md). Riwayat sesi lama ada di
[HANDOVER-riwayat.md](HANDOVER-riwayat.md).

Pemilik proyek berbahasa Indonesia. Jawab dalam bahasa Indonesia.

## 1. Proyek ini apa

Menulis ulang ERPNext (Python, di atas Frappe Framework) ke Rust, modul demi modul.

- Server Rust (`erpnext-server`) memakai **database PostgreSQL yang sama** dengan ERPNext
  ([ADR-001](keputusan/ADR-001-database.md)). Rute dan DocType yang belum diport diteruskan ke server Python.
- Angka (GL, Stock Ledger, pajak, total) **harus sama dengan Python**. Itu syarat utama, di atas kecepatan.
- Tujuan pemilik: dipakai di perusahaan sendiri, lalu dijual. Skala menengah dan besar, termasuk manufaktur.
- Posisi: **fase 0 GRAND-PLAN**, yaitu membuktikan bahwa Rust cukup lebih cepat sebelum biaya bertambah.

| Hal | Nilai |
|---|---|
| Folder lokal | `C:\Users\danar\Project\2026\erpnext-rust` |
| Repo | [harihandika/erpnext-rust](https://github.com/harihandika/erpnext-rust), publik |
| Sumber acuan | `..\erpnext` (frappe/erpnext `develop` commit `d3b730007`; lokal di branch `sync-upstream`, `ae7bf0019`). Di `auth-token-frappe`, bench mengunci frappe/frappe ke `0edf273d00` (lihat 3.1) |
| Laptop | Windows, PowerShell 5.1, `gh` sudah login, Python dan git terpasang |
| Tugas | 1.517: 230 selesai, 370 dikerjakan, 917 belum ([status.json](rencana-kerja/status.json)) |

## 2. Keadaan sekarang

- **Perbaikan token API ada di `auth-token-frappe` (`1ba30e3`), belum digabung ke `main`.** Rincian dan bukti
  sebelum dan sesudah perbaikan: [sesi/auth-token-frappe.md](sesi/auth-token-frappe.md).
- CI `1ba30e3` hijau (run 52886385437). Bench (run 52886487972) lulus: 34 cek API dan 121 cek alur beli-jual,
  **0 GAGAL**. Scheduler lulus. Uji beban terakhir tetap yang di bagian 4.
- `main` masih di `8ce9d6d` (CI hijau, run 52877580103). Bench terakhir di `main` (`9ef2f71`, run 52871263008)
  gagal 32 pemeriksaan karena Rust menolak token Frappe terbaru. Sesudah itu hanya dokumen yang berubah di `main`.
- `sle-bacaan-terbatas` dan `api-secret-hash` sudah digabung ke `main` lalu dihapus di lokal dan GitHub dengan
  izin pemilik. Cabang yang tersisa: `main` dan `auth-token-frappe`.
- Nomor baris yang disebut di sini perkiraan, jadi cek dengan grep.

## 3. Tugas berikutnya (urut)

Buat branch baru dari `main` untuk tiap tugas. Jangan bekerja langsung di `main`.

### 3.1 Autentikasi token API untuk Frappe terbaru (selesai di cabang fitur)

`auth-token-frappe` mendukung `api_secret` User berbentuk HMAC-SHA256 sejak [Frappe PR #50024](https://github.com/frappe/frappe/pull/50024).
Rust memakai teks UTF-8 `encryption_key` situs dan membandingkan hasil hex dengan `same_secret`. Hash salah,
kosong, atau rusak ditolak. Jalur Fernet lama hanya dipakai jika baris hash tidak ada. `bench migrate` tetap
menjadi tanggung jawab Frappe.

Berikutnya: review PR dan izin pemilik sebelum merge `--no-ff`. Setelah merge, pastikan CI dan bench di `main`
hijau (perubahan `bench.yml` memicu bench secara otomatis).

### 3.2 Antrikan posting stok untuk item yang sama (butuh keputusan pemilik)

Konflik baru terdeteksi saat menulis baris Bin, setelah seluruh pekerjaan selesai, lalu diulang. Di 16 pengguna
masih ada 500 `QueryDeadlockError` (kalah 20 kali berturut-turut). Kandidat: kunci per (item, gudang) yang diambil
**sebelum** snapshot transaksi (di `REPEATABLE READ`, `for update` sesudah snapshot tetap gagal bila baris sudah
diubah). Ini mengubah perilaku konkurensi: tulis ADR dengan alternatifnya, lalu minta keputusan.

Antrian itu hanya menyentuh submit. Error dan p95 saat **buat** draf (`stock` dan `journal` di 16 pengguna) tidak
menulis Bin; kemungkinan besar sumbernya rebutan `tabSeries` (bagian 8), yang butuh keputusan cara mengambil nomor
seri (bagian 11).

### 3.3 Sisa fase 0

- Beban baca-berat (daftar, laporan). Sejumlah laporan stok membaca **seluruh** tabel Stock Ledger Entry
  (`find` dengan filter `is_cancelled` saja, mis. `reports/stock_balance.rs` dan `reports/stock_ledger.rs`), jadi
  kemungkinan besar gagal pada data besar.
- Data besar (1 juta baris Stock Ledger, 100 ribu invoice); repost stok; job terjadwal.
- Uji beban untuk posting mundur yang serentak (uji beban sekarang hanya posting bertanggal sekarang).
- Kandidat percepatan yang belum dicoba: cache prepared statement di `PgStore` (profil run 51780255985: waktu parse
  dan bind lebih besar daripada eksekusi).

Utang yang diketahui: item serial/batch masih membaca seluruh riwayat saat posting (saldo per batch di `recompute`
dan `check_future_entries` di `bundle.rs`).

## 4. Hasil ukur dan status gerbang

Uji beban run 52239255044 (`c38136c`, 28 Des, sebelum perubahan Frappe di 3.1; runner 4 vCPU, klien dan PostgreSQL di mesin yang sama, 20 detik tiap jalan,
median 3 putaran). `journal` = Journal Entry; `stock` = semua pengguna mengeluarkan stok dari **satu** item.

| Skenario | Pengguna | Sisi | Siklus/s | p95 buat | p95 submit | Error (3 putaran) |
|---|---|---|---|---|---|---|
| journal | 4 | Python | 17,1 | 89 ms | 145 ms | 1.029 |
| journal | 4 | Rust | 57,9 (3,4x) | 114 ms | 77 ms | 0 |
| journal | 16 | Python | 17,7 | 257 ms | 298 ms | 964 |
| journal | 16 | Rust | 58,6 (3,3x) | 928 ms | 72 ms | 37 |
| stock | 4 | Python | 6,8 | 67 ms | 165 ms | 1.972 |
| stock | 4 | Rust | 19,4 (2,9x) | 70 ms | 598 ms | 1 |
| stock | 16 | Python | 7,2 | 274 ms | 339 ms | 1.758 |
| stock | 16 | Rust | 17,7 (2,5x) | 1.272 ms | 2.021 ms | 50 |

Riwayat panjang, 1 pengguna, p50 submit:

| Item | Python | Rust sebelum (run 52233149214) | Rust sesudah |
|---|---|---|---|
| baru | 78,0 ms | 34,2 ms | 27,5 ms |
| 10.000 entri | 77,5 ms | 409,9 ms | 27,5 ms |

- Sebelum perubahan (run 52233149214), `stock` Rust: 12,5 siklus/s di 4 pengguna dan 6,6 di 16 pengguna.
- Variasi antar-run runner besar: `journal` 4 pengguna, kodenya tidak diubah, 77,4 lalu 57,9 siklus/s.
- Integritas data lulus di semua jalan stok, di kedua sisi.
- Error Python: ditolak cepat dengan 508 `could not serialize access`, tidak diulang. Rust mengulang otomatis, jadi
  latensi Rust memuat semua ulangan.
- Memori server: Rust 112-123 MiB, Python 690-752 MiB.
- Waktu satu pengguna (alur beli-jual, run 52176833596): Rust 966 ms, Python 2.330 ms (2,4x).

**Gerbang fase 0 (GRAND-PLAN bagian 4 dan 5) masih belum lulus.** Targetnya p95 simpan dan submit di bawah 300 ms
serta throughput tulis 3x Python (atau memori sepertiga pada p95 yang sama). `stock` gagal pada p95 submit (4 dan 16
pengguna), p95 buat (16), dan throughput (2,9x dan 2,5x); p95 buat `journal` 16 pengguna juga gagal. GRAND-PLAN
menyebut: bila target tidak tercapai, hentikan penulisan ulang menyeluruh. Perbaikan 3.2 belum dicoba; keputusan
gerbang ada di pemilik.

## 5. Aturan wajib

- **Minta izin pemilik** sebelum merge atau push ke `main`, menghapus branch, deploy, atau tindakan lain yang sulit
  dibatalkan. Jangan force-push. Merge memakai `--no-ff`.
- Kerja di branch per tugas; `git push` ke branch fitur boleh.
- **Jangan menjalankan `cargo build`, `check`, `test`, atau `clippy` di laptop ini**: antivirus kantor memblokirnya.
  `cargo fmt` aman. Verifikasi lewat CI.
- Repo publik: jangan commit kredensial.
- Komentar kode, pesan commit, dan dokumen berbahasa Indonesia. rustfmt `max_width = 110`. MSRV 1.85: tanpa
  let-chains.
- Modul tidak menulis SQL; akses data lewat `ctx.store` atau `document::*` (ADR-001). Pipeline sinkron
  ([ADR-002](keputusan/ADR-002-pipeline-sinkron.md)).
- `erpnext-server` hanya untuk site uji atau salinan database.
- Setelah mengubah status tugas: edit `status.json`, lalu `python -I tools\gen_plan.py`.
- Akhiri sesi dengan memperbarui dokumen ini.

## 6. Cara verifikasi

**CI** (`ci.yml`, jalan pada tiap push, sekitar 11 menit): fmt, clippy `--all-features -D warnings`, tes di memori dan
di PostgreSQL 18.

**Bench ERPNext** (`bench.yml`, sekitar 10 menit; dengan uji beban sekitar 22 menit): site sekali pakai, lalu `smoke.py`, scheduler, dan `flow.py` (alur
beli-jual Python vs Rust, harus 0 GAGAL; catatan `old_parent` sudah diketahui).

```powershell
gh workflow run bench.yml --repo harihandika/erpnext-rust --ref <branch>               # sekitar 10 menit
gh workflow run bench.yml --repo harihandika/erpnext-rust --ref <branch> -f load=true  # plus uji beban, sekitar 22 menit
gh run list --repo harihandika/erpnext-rust --limit 6 --json databaseId,headBranch,headSha,workflowName,status,conclusion
gh run view <id> --repo harihandika/erpnext-rust --log > $env:TEMP\run.log
```

Di log beban cari `== Ringkasan beban` (ada dua: beban bersama, lalu riwayat panjang 1 pengguna), baris
`riwayat 10000 entri`, dan `integritas stok`. Di log bench cari `GAGAL` dan `== Waktu per langkah`.
`FRAPPE_HTTP_TIMING=1` membuat server mencetak waktu per fase permintaan.

## 7. Jebakan yang sudah pernah terjadi

- Perintah PowerShell yang lama atau gabungan kadang terputus (`^C`, "exit code unknown"), terutama `git push` dan `gh`.
  Alihkan output ke file (`cmd /c "git push origin x > %TEMP%\push.log 2>&1"`), lalu cek hasilnya dengan
  `git ls-remote --heads origin` sebelum mengulang.
- `gh run view --log` kadang menghasilkan file kosong, dan `gh run watch` bisa putus. Ulangi, atau polling dengan
  `gh run view <id> --json status,conclusion`.
- Di string PowerShell, backtick adalah karakter escape. Sunting file dengan alat edit, bukan `Replace` di PowerShell.
- Jangan menjalankan langkah yang saling bergantung secara paralel (pernah memicu workflow pada commit lama). Ini
  termasuk menyunting berkas lalu commit atau menjalankan skrip dalam satu kumpulan panggilan alat: urutannya tidak
  dijamin, dan pada sesi 28-31 Des sebuah skrip pernah jalan sebelum suntingannya masuk.
- Skrip Python yang dipipa dari string PowerShell (`$script | python -`) bisa gagal tanpa pesan. Tulis skrip ke berkas
  di `%TEMP%`, lalu jalankan `python -I <berkas>` dengan output dialihkan ke berkas log.
- `cargo fmt` bisa mengubah tata letak kode; baca ulang berkas sebelum menyuntingnya lagi dengan pencocokan teks.
- Di `auth-token-frappe`, `bench.yml` mengunci Frappe dan ERPNext. Cari `Frappe HEAD:` di log untuk memeriksa
  commit aktual. Pilot masih memakai rilis terbaru. Run sebelum `54a9b9a` mengikuti Frappe `develop` saat diulang.
- Setelah push, tunggu CI walau hanya dokumen atau tes: tes goyah pernah lolos sekali lalu gagal di `main`.
- State global per proses (mis. epoch `custom::Cache`) membuat tes paralel saling ganggu. Taruh tes seperti itu di
  berkas sendiri.
- `query::condition` membungkus kolom Date/Datetime dengan `coalesce` pada `<` dan `<=`, sehingga index tidak
  membatasi waktu. Di jalur panas, buat `Condition` langsung (lihat `condition` di `ledger.rs`).
- Kegagalan CI tersering: format, clippy (`then_some`, `cloned_ref_to_slice_refs`, `type_complexity`, `Debug` hilang).

## 8. Perilaku Rust yang perlu diketahui sebelum mengubah kode

| Perilaku | Akibat |
|---|---|
| `frappe_http::run` mengulang permintaan bila `Error::Deadlock`, paling banyak 20 kali, jeda acak | Closure operasi bertipe `Fn` dan bisa jalan berkali-kali. Efek di luar database wajib lewat `after_commit`/`after_rollback` |
| `PgPool` menyimpan daftar kolom 10 detik (`COLUMNS_TTL`); tulisan membaca ulang sekali per peminjaman | Pembacaan bisa tertinggal 10 detik dari `bench migrate` |
| `PgStore::find` dengan satu filter `name` di-cache selama transaksi | Dibuang saat tulis, commit, rollback; SQL mentah juga membuangnya |
| `custom::Cache` menyimpan registri Custom Field 10 detik | Perubahan dari Python terlambat paling lama 10 detik |
| Isolasi `REPEATABLE READ`; nomor dokumen dari satu baris `tabSeries` | Penyimpanan serentak berkonflik; ekor latensi p95 buat di 16 pengguna |
| Posting stok hanya mengunci satu entri sebelum waktu posting dan entri sesudahnya | Konkurensi dijaga tulisan baris Bin di `recompute`; jalur baru yang menulis Stock Ledger Entry wajib ikut menulis Bin |

## 9. Beda dengan Python yang diketahui

- Stock Reconciliation tanpa rate memakai `fallback_rate`; Python tidak memanggil `get_valuation_rate` di sana (belum
  dibandingkan).
- Agar situs lama tetap berjalan, Rust juga menerima `api_secret` User dalam format Fernet bila baris hash tidak
  ada. Frappe setelah PR #50024 hanya memeriksa hash untuk User.
- Status HTTP konflik tulis: Rust 500, Python 508.
- Respons REST Rust mengirim Float/Currency sebagai teks, Python sebagai angka (belum diuji klien).
- Kolom teks `""` dibaca Rust sebagai null, jadi tidak dikirim (`old_parent` di bench).
- Mapper: `make_mapped_doc` dan `map_docs` belum ada, jadi tombol Create di form masih ke Python. Product Bundle, order
  subkontrak, dan sebagian `target_doc` ditolak ([sesi/so-mappers.md](sesi/so-mappers.md),
  [sesi/po-mappers.md](sesi/po-mappers.md)).
- Invoice yang hanya menunjuk order ditolak bila barang sudah dikirim atau diterima (pembagian FIFO belum ada).
- Anggaran: GL dokumen stok hanya diperiksa `BudgetValidation`; baris Material Request tanpa `expense_account` tidak
  diperiksa ([sesi/budget-wiring.md](sesi/budget-wiring.md)).
- Bench belum mencakup pajak, termin, uang muka, retur, multi mata uang, serial/batch
  ([sesi/bench-flow.md](sesi/bench-flow.md)).

## 10. Peta kode

| Lokasi | Isi |
|---|---|
| `crates/frappe_meta`, `frappe_core`, `frappe_http` | metadata DocType; dokumen, permission, store (memori dan PostgreSQL), scheduler; REST API |
| `crates/erpnext_server` | binary; `registry()` mendaftarkan Quality, Accounts, Stock, Selling, Buying, mesin transaksi |
| `crates/erp_transactions` | mesin transaksi bersama (pajak, total, status, anggaran, GL stok) |
| `crates/erp_accounts_core`, `erp_accounts`, `erp_stock_core`, `erp_stock` | ledger dan dokumen akuntansi serta stok |
| `crates/erp_*` lain | modul ERPNext lain |
| `tools/bench/` | `smoke.py`, `prepare.py`, `flow.py`, `load.py` |
| `tools/golden/` | skrip pembangkit angka pembanding dari Python asli |
| `docs/modules/`, `docs/rencana-kerja/`, `docs/keputusan/`, `docs/sesi/` | rancangan modul, tugas, ADR, catatan sesi |

Cara menambah modul: salin JSON DocType (`python -I tools\sync_doctypes.py ..\erpnext <folder_modul> crates\<crate>`),
pakai `build.rs` seperti `crates/erp_quality/build.rs`, tulis `impl Controller for <Struct>`, port tes Python ke
`tests/`, dan daftarkan `pub fn register`.

## 11. Menunggu keputusan pemilik

Jangan diputuskan sendiri:
- Cara mengantrikan posting stok (3.2) dan cara mengambil nomor seri (transaksi terpisah berarti nomor bisa bolong).
- Kelanjutan bila gerbang fase 0 tetap gagal.
- Proteksi branch `main`, lingkungan dev tim, [ADR-004](keputusan/ADR-004-float-perhitungan.md) (`f64` atau
  `Decimal`; saran opsi E), target skala, berkas `LICENSE`, dan konsultasi hukum (GRAND-PLAN bagian 9).
