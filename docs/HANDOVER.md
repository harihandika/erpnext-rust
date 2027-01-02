# Serah terima: ERPNext ke Rust

**Diperbarui:** 2 Jan 2027. Pembaca baru (orang atau AI apa pun): baca [APLIKASI.md](APLIKASI.md) (aplikasi ini apa,
konsep, arsitektur), lalu dokumen ini, lalu [GRAND-PLAN.md](GRAND-PLAN.md). Riwayat sesi lama ada di
[HANDOVER-riwayat.md](HANDOVER-riwayat.md).

Pemilik proyek berbahasa Indonesia. Jawab dalam bahasa Indonesia.

## 1. Proyek ini apa

Menulis ulang ERPNext (Python, di atas Frappe Framework) ke Rust, modul demi modul.

- Server Rust (`erpnext-server`) memakai **database PostgreSQL yang sama** dengan ERPNext
  ([ADR-001](keputusan/ADR-001-database.md)). Rute dan DocType yang belum diport diteruskan ke server Python.
- Angka (GL, Stock Ledger, pajak, total) **harus sama dengan Python**. Itu syarat utama, di atas kecepatan.
- Tujuan pemilik (diperjelas 31 Des): sistem milik sendiri yang bisa dipasang berdampingan dengan ERPNext di
  perusahaan tempat pemilik bekerja berikutnya, tersambung dengan sistem lain, dan tahan dirawat bertahun-tahun.
  Skala menengah dan besar, termasuk manufaktur. Dijual sebagai produk bukan tujuan utama. Migrasi dibatasi sampai
  Accounts, Stock, Selling, Buying, Setup, dan Manufacturing; modul lain tetap dilayani ERPNext Python
  ([sesi/pengaman-otomasi.md](sesi/pengaman-otomasi.md)). Teks GRAND-PLAN belum disesuaikan; jangan mengubahnya tanpa
  izin pemilik.
- Posisi: **fase 0 GRAND-PLAN**, yaitu membuktikan bahwa Rust cukup lebih cepat sebelum biaya bertambah.

| Hal | Nilai |
|---|---|
| Folder lokal | `C:\Users\danar\Project\2026\erpnext-rust` |
| Repo | [harihandika/erpnext-rust](https://github.com/harihandika/erpnext-rust), publik |
| Sumber acuan | `..\erpnext` (frappe/erpnext `develop` commit `d3b730007`; lokal di branch `sync-upstream`, `ae7bf0019`). Frappe: frappe/frappe `develop` commit `0edf273d00`, dikunci di `bench.yml` lewat `FRAPPE_COMMIT` (lihat 3.1) |
| Laptop | Windows, PowerShell 5.1, `gh` sudah login, Python dan git terpasang |
| Tugas | 1.517: 230 selesai, 370 dikerjakan, 917 belum ([status.json](rencana-kerja/status.json)) |

## 2. Keadaan sekarang

- **`main` di `41c77c4`** (2 Jan 2027, CI run 53286197879 dan bench run 53286197883 hijau: 161 ok, 0 GAGAL). Memuat secara berurutan:
  - `sle-bacaan-terbatas`: posting stok tidak lagi membaca seluruh riwayat, `fallback_rate` dibatasi waktu posting
    seperti Python, skenario beban `stock-history` ([sesi/sle-bacaan-terbatas.md](sesi/sle-bacaan-terbatas.md));
  - tabel cakupan Rust di [APLIKASI.md](APLIKASI.md) bagian 6;
  - `pengaman-otomasi` (hanya dokumen): arah proyek, rancangan pengaman otomasi, review PR #1
    ([sesi/pengaman-otomasi.md](sesi/pengaman-otomasi.md), [sesi/review-pr1-auth-token-frappe.md](sesi/review-pr1-auth-token-frappe.md));
  - [PR #1](https://github.com/harihandika/erpnext-rust/pull/1) (`auth-token-frappe`, digabung 2 Jan dengan izin
    pemilik): token API User memakai HMAC-SHA256 seperti Frappe terbaru, fallback Fernet dipertahankan (3.1), commit
    Frappe dikunci di bench. Di `4cb7d5c` bench lulus (run 53265628802: 155 ok, 0 GAGAL);
  - PR #2 (`laporan-stok-terbatas`, digabung 2 Jan dengan izin pemilik), lihat butir berikut.
- **Laporan stok: [PR #2](https://github.com/harihandika/erpnext-rust/pull/2)**, cabang `laporan-stok-terbatas`. Stock
  Balance dan Stock Ledger membatasi pembacaan Stock Ledger Entry, dan `pg.rs` mengirim `IN` teks di atas 30.000 nilai
  sebagai satu parameter JSON. [Hasil dan cara mengulang](sesi/laporan-stok-terbatas.md).
  - Dengan 1 juta entri item lain, median Stock Balance 2,60 ms di Rust dan 9,08 ms di Python; Stock Ledger 2,58 ms
    dan 9,34 ms (run 52908003640). Mesin laporan dipanggil langsung; rute `frappe.desk.query_report.run` dengan
    upstream masih ke Python.
  - Ditinjau tiga agent independen 2 Jan; temuan tes, tanggal, dan entri tanpa tanggal diperbaiki sebelum digabung.
  - **Keunggulan itu hilang bila banyak entri lolos filter.** Dengan 10.001 entri dalam periode, Stock Balance butuh
    4.672 ms di Rust dan 139 ms di Python, karena satu query per voucher
    ([sesi/uji-laporan-data-besar.md](sesi/uji-laporan-data-besar.md)). Diperbaiki di cabang `percepat-laporan-stok` (setara Python, 105 ms); belum digabung.
  - STK-07-042 dan STK-07-043 tetap `dikerjakan`. PR ini tidak mengubah posting, nomor seri, atau rute HTTP.
- **Cabang lain:**

  | Cabang | Isi | Status |
  |---|---|---|
  | `usulan-antrean-stok` (`ff402c9`) | [ADR-007](https://github.com/harihandika/erpnext-rust/blob/ff402c9/docs/keputusan/ADR-007-antrean-posting-stok.md), usulan antrian submit stok | menunggu keputusan pemilik (3.2) |
  | `uji-laporan-stok` (`bcff4e8`) | gabungan lama PR #1 dan PR #2 untuk uji integrasi | tidak diperlukan lagi sejak PR #1 masuk `main`; **jangan di-merge** |
  | `uji-laporan-data-besar` | kasus bench untuk entri yang lolos filter, dan hasilnya | CI dan bench hijau; belum digabung |
  | `auth-token-frappe`, `laporan-stok-terbatas`, `pengaman-otomasi` | sudah digabung ke `main` | belum dihapus; hapus hanya dengan izin pemilik |

- Uji beban terakhir: run 52239255044 (`c38136c`, 28 Des), 155 ok, 0 GAGAL, 30 cek integritas stok ok (bagian 4).
- Mesin menjalankan beberapa proses `codex` dan `opencode` (cek dengan `Get-Process | Where-Object ProcessName -match
  'codex|opencode'`). Jangan dua agen di folder yang sama. Folder utama berada di branch `laporan-stok-terbatas`; worktree
  lain ada di `C:\Users\danar\Project\2026\erpnext-rust-wt\` (lihat `git worktree list`).
- Tidak ada pekerjaan setengah jadi di `main`. Nomor baris yang disebut di sini perkiraan; cek dengan grep.

## 3. Tugas berikutnya (urut)

Buat cabang baru dari `main` untuk tiap tugas. Jangan bekerja langsung di `main`.

### 3.0 Urutan kerja

1. Periksa bench 1 juta entri di `percepat-laporan-stok` (3.3), lalu gabungkan dengan izin pemilik (memuat juga
   `uji-laporan-data-besar`).
2. Pengaman otomasi (3.4), setelah pemilik memutuskan butir-butirnya.
3. Tentukan versi target ERPNext (3.5).
4. Antrian posting stok (3.2) dan sisa fase 0 (3.3).

### 3.1 Autentikasi token API untuk Frappe terbaru (selesai di PR #1, ada sisa)

Frappe [PR #50024](https://github.com/frappe/frappe/pull/50024) (commit `c85b1a84d3`, digabung ke `develop` 28 Des
19:14 UTC, di-backport ke `version-16` dan `version-15` pada hari yang sama) menyimpan `api_secret` milik User sebagai
`HMAC-SHA256(encryption_key, api_secret)` berbentuk hex di `__Auth` dengan `encrypted = 0`. Sebelumnya Fernet dengan
`encrypted = 1`. Rust yang hanya membaca format lama menjawab 401 untuk semua permintaan bertoken, termasuk di situs
sungguhan yang memperbarui Frappe.

Acuan Python (frappe `0edf273d00`):

- `hash_api_secret`: `hmac.new(get_encryption_key().encode(), api_secret.encode(), hashlib.sha256).hexdigest()`.
  Kuncinya teks `encryption_key` dari site config apa adanya (byte UTF-8), **bukan** hasil decode base64-nya.
- `check_api_secret(user, secret)`: baca `__Auth.password` dengan `doctype = 'User'`, `fieldname = 'api_secret'`,
  `encrypted = 0`, lalu `hmac.compare_digest` dengan hash di atas.
- `validate_api_key_secret` (`frappe/auth.py`): DocType User memakai `check_api_secret`; DocType lain tetap Fernet.
- Patch `hash_user_api_secrets` (`v17_0` di `develop` dan `version-16`, `v16_0` di `version-15`) mengganti secret lama
  saat `bench migrate`. Situs yang belum migrate masih menyimpan Fernet (`encrypted = 1`). Migrasi tetap tanggung jawab
  Frappe; Rust tidak menulis ulang secret.

Di Rust (`validate_api_key_secret`, `frappe_core/src/auth.rs`):

- Bila baris hash ada, hanya hash yang menentukan: hash salah, kosong, atau rusak ditolak. Perbandingan memakai
  `same_secret`. Jalur Fernet lama hanya dipakai jika baris hash tidak ada.
- `hmac` memakai versi 0.12; `hmac` 0.13 memakai `digest` 0.11 dan tidak cocok dengan `sha2` 0.10.

**Keputusan pemilik, 2 Jan 2027 (pilihan A):** fallback Fernet dipertahankan supaya token tetap jalan di situs yang
Frappe-nya belum diperbarui atau belum `bench migrate`. Akibatnya ada beda dengan Python yang diterima (bagian 9).
Pilihan yang tidak diambil:

- B, membatasi fallback lewat `tabPatch Log`: tidak menutup keadaan 1 dan 2 di bagian 9, karena di sana patch-nya
  memang belum tercatat.
- C, menghapus fallback: situs dengan Frappe lama tidak bisa memakai token di Rust. Ambil pilihan ini bila versi target
  (3.5) sudah pasti memakai hash.

Temuan kecil review yang dikerjakan di PR #1: jalur hash menjawab 401 (bukan 417) bila `encryption_key` tidak ada atau
kosong, tes untuk kunci kosong dan kunci yang bukan format Fernet, serta komentar fungsi.

Sisa: prosedur menaikkan `FRAPPE_COMMIT`, dan run terjadwal ke Frappe `develop` yang bukan gerbang. Dengan commit
dikunci, perubahan Frappe berikutnya baru terlihat ketika `FRAPPE_COMMIT` dinaikkan. Rincian dan bukti:
[sesi/auth-token-frappe.md](sesi/auth-token-frappe.md).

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

- Beban baca: sudah diukur untuk dua laporan stok dengan 10.000 entri lolos filter
  ([hasil](sesi/uji-laporan-data-besar.md)); Rust lebih lambat di semua kasus itu. Urutan perbaikan: (1) ambil voucher
  pembukaan sekaligus seperti `get_opening_vouchers`, bukan satu query per voucher di `is_opening`; (2) cari saldo terakhir
  per item dan gudang di database, bukan memuat seluruh riwayat. Daftar (`GET /api/resource`) belum diukur.
- Data besar (1 juta baris Stock Ledger, 100 ribu invoice); repost stok; job terjadwal. Yang sudah diukur baru dua
  laporan dengan 1 juta entri item lain; posting dan baris yang lolos filter belum.
- Uji beban untuk posting mundur yang serentak (uji beban sekarang hanya posting bertanggal sekarang).
- Kandidat percepatan yang belum dicoba: cache prepared statement di `PgStore` (profil run 51780255985: waktu parse
  dan bind lebih besar daripada eksekusi).

Utang yang diketahui: item serial/batch masih membaca seluruh riwayat saat posting (saldo per batch di `recompute`
dan `check_future_entries` di `bundle.rs`).

### 3.4 Pengaman otomasi situs Frappe (butuh keputusan pemilik)

Rust belum menjalankan Webhook, Workflow, Server Script, Notification, Assignment Rule, Document Naming Rule, dan
Auto Repeat, sehingga dokumen yang ditulis lewat REST API Rust melewatinya tanpa pesan. Untuk sistem yang akan
dipasang di perusahaan lain dan tersambung ke sistem lain, ini celah terbesar. Rancangan lengkap, 18 kasus tes,
fixture, temuan, dan tujuh butir keputusan ada di [sesi/pengaman-otomasi.md](sesi/pengaman-otomasi.md). Belum ada kode.

Ringkas: bila situs punya otomasi aktif yang berlaku untuk DocType yang dilayani Rust, operasi tulis (dan baca, untuk
Permission Query) diteruskan ke Python; tanpa upstream ditolak dengan 4xx dan database tidak berubah. Tulis tes dulu,
buktikan merah, lalu implementasi. Dua hal yang harus ditentukan lebih dulu: apakah guard juga menutup dokumen efek
samping (GL Entry, Stock Ledger Entry, Bin) lewat pipeline, dan metadata tabel otomasi (JSON DocType belum ada di repo).
Agen penelusur (peta mekanisme Frappe dan titik keputusan proxy) belum sempat jalan; jalankan dulu.

### 3.5 Versi target ERPNext

Bench dan kode mengikuti Frappe dan ERPNext `develop` (calon v17), yang berpisah dari `version-16` sejak 12 Jan 2026.
Rilis stabil terbaru: `version-16` (ERPNext v16.64.2). Server belum memeriksa versi ERPNext saat mulai. Perubahan
penyimpanan `api_secret` di PR #1 ternyata sudah di-backport ke `version-16` dan `version-15` pada 28 Des, jadi
perbedaan antarversi nyata. Pemilik perlu menentukan: sasar `version-16` (kode disesuaikan dulu) atau tetap `develop`
dengan commit dikunci lalu pindah ke v17 saat rilis. Keputusan ini juga menentukan kapan fallback Fernet bisa dihapus
(3.1). Tambahkan juga cek versi saat mulai dan pilihan modul per situs.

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
gh workflow run bench.yml --repo harihandika/erpnext-rust --ref <branch> -f large_stock=true  # 1 juta entri item lain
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
- `bench.yml` mengunci Frappe dan ERPNext; cari `Frappe HEAD:` di log untuk memeriksa commit aktual. Pilot masih memakai
  rilis terbaru, jadi bench masih bisa merah tanpa perubahan di repo ini. Untuk memastikan, jalankan ulang run hijau
  lama: `gh run rerun <id> --repo harihandika/erpnext-rust`. Run sebelum `54a9b9a` belum mengunci Frappe dan mengikuti
  `develop` saat diulang, jadi hasilnya bisa berubah.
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

- **Izin:** Custom DocPerm (Role Permission Manager) dan field `mask` belum dibaca, jadi izin yang dicabut admin tetap
  berlaku lewat REST Rust (`frappe_core/src/permissions.rs`).
- Rust tidak menjalankan otomasi situs Frappe (Webhook, Workflow, Server Script, Notification, Assignment Rule,
  Document Naming Rule, Auto Repeat) untuk dokumen yang ditulis lewat API-nya (tugas 3.4).
- Stock Reconciliation tanpa rate memakai `fallback_rate`; Python tidak memanggil `get_valuation_rate` di sana (belum
  dibandingkan).
- Token API User: bila baris hash tidak ada, Rust juga menerima `api_secret` berformat Fernet. Frappe sejak PR #50024
  (`develop`, dan backport `version-16` serta `version-15`, semuanya 28 Des 2026) hanya memeriksa hash. Secret yang
  benar tetap diperlukan, tetapi token yang sama dijawab 200 oleh Rust dan 401 oleh Python bila:
  1. kode Frappe sudah diperbarui tetapi `bench migrate` belum jalan (masalah migrasi bisa tertutup bila klien memakai
     Rust);
  2. backup dari sebelum pembaruan dipulihkan dan belum di-migrate;
  3. aplikasi lain menulis secret Fernet langsung dengan `set_encrypted_password("User", ..., "api_secret")`.

  Beda ini disetujui pemilik 2 Jan 2027. Membatasi fallback lewat `tabPatch Log` tidak menutup keadaan 1 dan 2. Hapus
  fallback bila versi target sudah pasti memakai hash (3.1, 3.5).
- `encryption_key` berupa teks kosong: Python memakai teks kosong sebagai kunci HMAC sehingga hash bisa cocok; Rust
  menolak dengan 401. Di jalur Fernet, kunci yang tidak ada, kosong, atau salah format dijawab 417.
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
- Tujuh butir pengaman otomasi di [sesi/pengaman-otomasi.md](sesi/pengaman-otomasi.md) (kontrak, kode penolakan,
  cache, cek per ulangan, ruang lingkup dokumen efek samping, tabel anak, urutan untuk Guest).
- Versi target ERPNext (3.5), dan apakah teks GRAND-PLAN disesuaikan dengan arah 31 Des (sistem sendiri, migrasi
  sampai manufaktur, gerbang keandalan).
- Cara mengantrikan posting stok (3.2) dan cara mengambil nomor seri (transaksi terpisah berarti nomor bisa bolong).
- Kelanjutan bila gerbang fase 0 tetap gagal.
- Proteksi branch `main`, lingkungan dev tim, [ADR-004](keputusan/ADR-004-float-perhitungan.md) (`f64` atau
  `Decimal`; saran opsi E), target skala, berkas `LICENSE`, dan konsultasi hukum (GRAND-PLAN bagian 9).
