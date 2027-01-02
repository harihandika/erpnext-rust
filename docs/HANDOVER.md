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
| Sumber acuan | `..\erpnext` (frappe/erpnext `develop` commit `d3b730007`; lokal di branch `sync-upstream`, `ae7bf0019`). Frappe: frappe/frappe `develop`, **tidak dikunci** (lihat 3.1) |
| Laptop | Windows, PowerShell 5.1, `gh` sudah login, Python dan git terpasang |
| Tugas | 1.517: 230 selesai, 370 dikerjakan, 917 belum ([status.json](rencana-kerja/status.json)) |

## 2. Keadaan cabang per 31 Des

**Laporan stok, 31 Des:** `laporan-stok-terbatas` dari `main` `8ce9d6d` membatasi pembacaan Stock Ledger Entry
untuk Stock Balance dan Stock Ledger. [CI 463a852](https://github.com/harihandika/erpnext-rust/actions/runs/52908970785):
memori dan PostgreSQL masing-masing 560 lulus, 0 gagal, 5 diabaikan. [Hasil dan cara mengulang](sesi/laporan-stok-terbatas.md).
Kedua tugas masih `dikerjakan`. Cabang ini tidak mengubah posting, nomor seri atau rute HTTP.

- [PR #1](https://github.com/harihandika/erpnext-rust/pull/1) memperbaiki 401 pada Frappe terbaru. Dahulukan
  review PR itu. `uji-laporan-stok` memuat perbaikan autentikasi dan laporan dengan Frappe `0edf273d00` khusus
  untuk uji integrasi. Untuk review laporan pakai `laporan-stok-terbatas`. Belum ada merge ke `main`.
- [Bench 52908003640](https://github.com/harihandika/erpnext-rust/actions/runs/52908003640) lulus: 34 cek API,
  121 cek alur beli-jual, scheduler dan enam perbandingan laporan. Dengan tambahan **1 juta entri item lain**,
  median Stock Balance 2,60 ms di Rust dan 9,08 ms di Python; Stock Ledger 2,58 ms dan 9,34 ms. Kedua mesin
  laporan dipanggil langsung. Rute `frappe.desk.query_report.run` dengan upstream masih ke Python.
- [ADR-007](https://github.com/harihandika/erpnext-rust/blob/ff402c9/docs/keputusan/ADR-007-antrean-posting-stok.md)
  di `usulan-antrean-stok` menunggu keputusan pemilik (3.2). Dua worktree pengujian dan usulan tetap ada.

<details>
<summary>Arsip sebelum sesi laporan. Cabang sle-bacaan-terbatas dan api-secret-hash sudah dihapus dengan izin pemilik.</summary>

- **Semua pekerjaan ada di `main`.** Sesi 28-31 Des menggabungkan:
  - `sle-bacaan-terbatas` (`9ef2f71`): posting stok tidak lagi membaca seluruh riwayat, `fallback_rate` dibatasi
    waktu posting seperti Python, dan ada skenario beban `stock-history`
    ([sesi/sle-bacaan-terbatas.md](sesi/sle-bacaan-terbatas.md));
  - `api-secret-hash`: hanya dokumen, yaitu temuan di bawah dan tabel cakupan Rust di [APLIKASI.md](APLIKASI.md)
    bagian 6.
- **Bench di `main` merah** (run 52871263008, 32 GAGAL), CI hijau. Penyebabnya perubahan Frappe `develop`, bukan kode
  repo ini: commit `359629d` yang dulu hijau dijalankan ulang (run 52200356025, percobaan 2) dan gagal sama persis.
  Semua kegagalan berawal dari 401 pada permintaan bertoken. Perbaikan: tugas 3.1, **belum dimulai**.
- Bench hijau terakhir (run 52239255044, `c38136c`): 155 ok, 0 GAGAL, gabungan `smoke.py` (34 cek) dan alur beli-jual
  `flow.py` (121 cek); 30 cek integritas stok uji beban ok.
- Branch `sle-bacaan-terbatas` dan `api-secret-hash` sudah digabung tetapi belum dihapus, lokal maupun remote
  (menghapus butuh izin pemilik). Tidak ada worktree tambahan dan tidak ada pekerjaan setengah jadi.
- Nomor baris yang disebut di sini perkiraan, jadi cek dengan grep.

</details>

## 3. Tugas berikutnya (urut)

Untuk setiap tugas, buat cabang baru dari `main`. Jangan bekerja langsung di `main`.

**3.1 sudah ditangani di `auth-token-frappe`.** Tunggu review dan izin pemilik untuk merge. Ulangi CI dan bench
di `main` setelah penggabungan. Rincian berikut untuk menelusuri perubahan Frappe.

<details>
<summary>Riwayat tugas 3.1 dan acuan Python</summary>

### 3.1 Perbaiki autentikasi token API untuk Frappe terbaru

Frappe `develop` PR #50024 (commit `c85b1a84d3`, digabung 28 Des 19:14 UTC) menyimpan `api_secret` milik User sebagai
`HMAC-SHA256(encryption_key, api_secret)` berbentuk hex di `__Auth` dengan `encrypted = 0`. Sebelumnya Fernet dengan
`encrypted = 1`. `validate_api_key_secret` (`frappe_core/src/auth.rs`) hanya membaca yang lama, jadi semua permintaan
bertoken dijawab 401. Ini juga berlaku di situs sungguhan yang memperbarui Frappe.

Acuan Python (frappe `develop` sesudah PR itu):

- `hash_api_secret`: `hmac.new(get_encryption_key().encode(), api_secret.encode(), hashlib.sha256).hexdigest()`.
  Kuncinya teks `encryption_key` dari site config apa adanya (byte UTF-8), **bukan** hasil decode base64-nya.
- `check_api_secret(user, secret)`: baca `__Auth.password` dengan `doctype = 'User'`, `fieldname = 'api_secret'`,
  `encrypted = 0`, lalu `hmac.compare_digest` dengan hash di atas.
- `validate_api_key_secret` (`frappe/auth.py`): DocType User memakai `check_api_secret`; DocType lain tetap Fernet.
- Patch `v17_0.hash_user_api_secrets` mengganti secret lama saat `bench migrate`. Situs yang belum migrate masih
  menyimpan Fernet (`encrypted = 1`).

Usul (belum disetujui pemilik):

- Untuk User, cek hash lewat `store.password_hash("User", user, "api_secret")` (sudah ada di `PgStore`). Bila tidak ada
  baris hash, pakai cara lama supaya situs Frappe versi sebelumnya tetap jalan. Bandingkan dengan `same_secret` (waktu
  tetap). `sha2` 0.10 sudah jadi dependensi; tambahkan `hmac = "0.12"` (versi yang sudah ada di `Cargo.lock` lewat
  `pbkdf2`). `hmac` 0.13 memakai `digest` 0.11 dan tidak cocok dengan `sha2` 0.10.
- Tes yang perlu diubah atau ditambah: `crates/frappe_core/tests/api_auth.rs` dan
  `crates/frappe_http/tests/resource_http.rs` (keduanya menyimpan secret dengan `set_encrypted_password`). Tambahkan
  vektor uji yang dihitung dengan rumus Python di atas.
- Kunci commit Frappe di `bench.yml` (sekarang `--frappe-branch develop`; pilot juga memakai rilis terbaru), supaya
  bench tidak berubah tanpa perubahan di repo. Pilih commit yang sudah memuat PR #50024.

Selesai bila CI hijau dan `bench.yml` 0 GAGAL. Kegagalan lain dari perubahan upstream bisa masih tertutup oleh 401.

</details>

### 3.2 Antrikan posting stok untuk item yang sama (butuh keputusan pemilik)

**31 Des:** usulan ADR-007 sudah ditulis. Pilih antara mempertahankan pengulangan, mencoba kunci lokal per
(site, item, gudang) dalam satu proses, atau menggunakan kunci sesi PostgreSQL lintas proses. Cakupan, batas
tunggu, dan respons bila waktu habis perlu keputusan pemilik.

Permasalahan awal:

Konflik baru terdeteksi saat menulis baris Bin, setelah seluruh pekerjaan selesai, lalu diulang. Di 16 pengguna
masih ada 500 `QueryDeadlockError` (kalah 20 kali berturut-turut). Kandidat: kunci per (item, gudang) yang diambil
**sebelum** snapshot transaksi (di `REPEATABLE READ`, `for update` sesudah snapshot tetap gagal bila baris sudah
diubah). Ini mengubah perilaku konkurensi: tulis ADR dengan alternatifnya, lalu minta keputusan.

Antrian itu hanya menyentuh submit. Error dan p95 saat **buat** draf (`stock` dan `journal` di 16 pengguna) tidak
menulis Bin; kemungkinan besar sumbernya rebutan `tabSeries` (bagian 8), yang butuh keputusan cara mengambil nomor
seri (bagian 11).

### 3.3 Sisa fase 0

- Beban baca: ukur daftar dan laporan ketika banyak entri **lolos** filter. Uji `laporan-stok-terbatas` menambah
  riwayat item lain. Stock Balance masih memerlukan riwayat relevan sebelum tanggal awal; Stock Ledger masih
  memuat riwayat relevan untuk mencari saldo terakhir per item dan gudang.
- Data besar (1 juta baris Stock Ledger, 100 ribu invoice); repost stok; job terjadwal. Yang sudah diukur baru dua
  laporan dengan 1 juta entri item lain; posting dan baris yang lolos filter belum.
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

**Bench ERPNext** (`bench.yml`, sekitar 10 menit; dengan uji beban sekitar 22 menit): site sekali pakai, lalu
`smoke.py`, scheduler, `flow.py` (alur beli-jual Python vs Rust, harus 0 GAGAL; catatan `old_parent` sudah
diketahui) dan `stock_reports.py` (membandingkan langsung dua laporan, 10.000 entri item lain secara bawaan).

```powershell
gh workflow run bench.yml --repo harihandika/erpnext-rust --ref <branch>               # sekitar 10 menit
gh workflow run bench.yml --repo harihandika/erpnext-rust --ref <branch> -f load=true  # plus uji beban, sekitar 22 menit
gh workflow run bench.yml --repo harihandika/erpnext-rust --ref uji-laporan-stok -f large_stock=true  # 1 juta entri item lain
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
- Bench memakai Frappe `develop` dan rilis pilot terbaru, jadi bisa merah tanpa perubahan di repo ini. Untuk
  memastikan, jalankan ulang run hijau lama: `gh run rerun <id> --repo harihandika/erpnext-rust`.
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
- Token API: Rust hanya memahami `api_secret` terenkripsi Fernet (Frappe sebelum PR #50024); Frappe terbaru menyimpan
  hash, jadi semua permintaan bertoken ke Rust dijawab 401 (tugas 3.1).
- Status HTTP konflik tulis: Rust 500, Python 508.
- Respons REST Rust mengirim Float/Currency sebagai teks, Python sebagai angka (belum diuji klien).
- Kolom teks `""` dibaca Rust sebagai null, jadi tidak dikirim (`old_parent` di bench).
- Tanggal filter Stock Balance, Stock Ledger, Serial and Batch Wise Stock Balance, dan Available Serial No: Rust menerima
  `YYYY-M-D` dengan atau tanpa jam. Bentuk lain yang masih dibaca `getdate` Python (mis. `31-12-2026`) ditolak.
- Opname dengan `serial_no`, atau `batch_no` bersama `serial_no`/bundle, langsung di Stock Ledger Entry: saldo awal dan
  masuk Stock Balance bisa berbeda dari Python (`prepare_item_warehouse_map`). Belum dikerjakan.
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
| `tools/bench/` | `smoke.py`, `prepare.py`, `flow.py`, `load.py`, `stock_reports.py` (dengan `crates/erpnext_server/examples/stock_reports.rs`) |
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
