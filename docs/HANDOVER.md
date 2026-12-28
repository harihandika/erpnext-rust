# Serah terima: ERPNext ke Rust

**Diperbarui:** 28 Des 2026. Pembaca baru (orang atau AI apa pun): baca [APLIKASI.md](APLIKASI.md) (aplikasi ini apa,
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
| Sumber acuan | `..\erpnext` (frappe/erpnext `develop` commit `d3b730007`; lokal di branch `sync-upstream`, `ae7bf0019`). Frappe: frappe/frappe `develop` |
| Laptop | Windows, PowerShell 5.1, `gh` sudah login, Python dan git terpasang |
| Tugas | 1.517: 230 selesai, 370 dikerjakan, 917 belum ([status.json](rencana-kerja/status.json)) |

## 2. Keadaan sekarang

- **Semua pekerjaan ada di `main`**, termasuk `load-stock` (skenario beban stok, perbaikan tes cache yang goyah, dan
  dokumen ini). Pastikan CI terbaru di `main` hijau dengan perintah di bagian 6.
- Bench terakhir di `main` (run 52200356025, commit `359629d`): 155 ok, 0 GAGAL. Angka itu gabungan `smoke.py`
  (34 cek) dan alur beli-jual `flow.py` (121 cek).
- Hanya ada branch `main`, di remote maupun lokal. Tidak ada worktree tambahan.
- Tidak ada pekerjaan setengah jadi. Tugas 3.2 **belum dimulai**: belum ada kode yang diubah untuknya.
- Dokumen serah terima sudah diuji sekali oleh agen tanpa konteks (28 Des) dan temuannya diperbaiki; sesudah perbaikan
  tidak diuji ulang. Nomor baris yang disebut di sini perkiraan, jadi cek dengan grep.

## 3. Tugas berikutnya (urut)

### 3.1 Mulai dari branch baru

Buat branch dari `main` untuk tugas 3.2. Jangan bekerja langsung di `main`.

### 3.2 Ubah pembacaan Stock Ledger agar tidak membaca seluruh riwayat

**Masalah.** `entries()` di `crates/erp_stock_core/src/ledger.rs` (sekitar baris 105) membaca **semua** Stock Ledger
Entry aktif untuk satu (item, gudang) dengan `for update`, pada tiap posting. Biayanya tumbuh bersama riwayat; di data
produksi (jutaan baris) tidak bisa dipakai.

**Pemakai `entries()`** (periksa lagi dengan grep sebelum mengubah):

| Pemakai | Yang dibutuhkan |
|---|---|
| `balance_at` | satu entri terakhir pada atau sebelum waktu `at`, urut `posting_datetime` lalu `creation` |
| `fallback_rate` (sekitar baris 254) | sekarang: entri terakhir dengan `valuation_rate >= 0` selain voucher yang diproses, **tanpa batas waktu**. Lihat beda dengan Python di bawah |
| `recompute` (sekitar baris 402) | satu entri sebelum `from`, semua entri sejak `from`, **dan** semua entri sebelum `from` yang punya `serial_and_batch_bundle` (baris 424-430, untuk saldo per batch dan nomor seri) |

- `balance_at` juga dipakai di jalur posting dan validasi: `outgoing_rate` (submit Stock Entry),
  `check_reserved_stock`, `stock_reconciliation.rs`, `stock_reservation.rs`, endpoint di `erp_stock`,
  `erp_transactions/returns.rs`, dan `putaway.rs`.
- Item serial/batch: saldo awal per batch di `recompute` membaca satu bundle per entri lama, jadi mengubah `entries()`
  saja belum menghilangkan pembacaan seluruh riwayat untuk item itu. Uji beban `stock` memakai item tanpa serial/batch.
- **Beda dengan Python pada `fallback_rate`** (dibaca dari kode, belum dibuktikan dengan tes): Python membatasi ke
  entri sebelum waktu posting voucher (`get_prior_ledger_condition`, sekitar baris 3189), Rust mengambil entri
  terakhir walau waktunya sesudah voucher. Pada posting mundur rate bisa berbeda. Buktikan dengan tes, lalu samakan
  dengan Python.

**Acuan Python** (`..\erpnext\erpnext\stock\stock_ledger.py`): `get_previous_sle` (sekitar baris 2879, `limit 1`),
`get_previous_sle_of_current_voucher` (2827), `get_sle_after_datetime` (2704), `get_stock_ledger_entries` (2900),
`get_valuation_rate` (3103, acuan `fallback_rate`), `update_qty_in_future_sle` (3267),
`update_entries_after.build` (1013).

**Petunjuk.** `ctx.store.query(doctype, &StoreQuery { conditions, order, limit, lock, .. })` sudah ada
(`crates/frappe_core/src/query.rs`: `condition`, `order`, `RowLock`), dan jalan di `MemoryStore` maupun `PgStore`.
Kode modul tidak boleh menulis SQL (ADR-001).

**Hati-hati.** `for update` atas seluruh riwayat sekarang ikut mengunci. Bila yang dikunci tinggal sebagian, keamanan
konkurensi bergantung pada konflik tulis baris Bin. Buktikan dengan cek integritas `load.py`.

**Selesai bila:**
1. CI hijau, termasuk tes `ledger`, `valuation`, `reposting`, `stock_entry`, dan golden test.
2. `bench.yml` 0 GAGAL (angka sama dengan Python).
3. Uji beban `stock`: semua cek integritas `ok`.
4. Biaya posting tidak lagi tumbuh bersama riwayat: dengan 1 pengguna (tanpa rebutan), p50 submit pada item dengan
   riwayat panjang (mis. 10.000 entri) hampir sama dengan pada item baru (usul batas: selisih di bawah 20%).
   `load.py` belum bisa mengisi riwayat panjang, jadi tambahkan dulu dan ukur sebelum mengubah kode.

Jangan memakai pertumbuhan latensi di 16 pengguna sebagai ukuran tugas ini. Riwayatnya pendek (sekitar 160 entri per
jalan) tetapi p50 naik 0,5 ke 2,2 detik, jadi penyebab utamanya kemungkinan rebutan (3.4).

### 3.3 Ukur ulang dengan rebutan

Jalankan uji beban `stock` lagi pada 4 dan 16 pengguna dan bandingkan dengan tabel di bagian 4. Nilai
`LOAD_SCENARIOS`, `LOAD_LEVELS`, dan `LOAD_ROUNDS` ditulis tetap di `.github/workflows/bench.yml`; untuk percobaan,
ubah di branch sementara.

### 3.4 Antrikan posting stok untuk item yang sama (butuh keputusan pemilik)

Sekarang konflik baru terdeteksi saat menulis baris Bin, setelah seluruh pekerjaan selesai, lalu diulang. Kandidat:
kunci per (item, gudang) yang diambil **sebelum** snapshot transaksi (di `REPEATABLE READ`, `for update` sesudah
snapshot tetap gagal bila baris sudah diubah). Ini mengubah perilaku konkurensi: tulis ADR dengan alternatifnya, lalu
minta keputusan.

### 3.5 Sisa fase 0

Beban baca-berat (daftar, laporan); data besar (1 juta baris Stock Ledger, 100 ribu invoice); repost stok; job
terjadwal. Kandidat percepatan yang belum dicoba: cache prepared statement di `PgStore` (profil run 51780255985: waktu
parse dan bind lebih besar daripada eksekusi).

## 4. Hasil ukur dan status gerbang

Uji beban run 52191126194 (runner 4 vCPU, klien dan PostgreSQL di mesin yang sama, 20 detik tiap jalan, median 3
putaran). `journal` = Journal Entry; `stock` = semua pengguna mengeluarkan stok dari **satu** item.

| Skenario | Pengguna | Sisi | Siklus/s | p95 buat | p95 submit | Error (3 putaran) |
|---|---|---|---|---|---|---|
| journal | 4 | Python | 15,2 | 65 ms | 119 ms | 880 |
| journal | 4 | Rust | 68,6 (4,5x) | 36 ms | 33 ms | 0 |
| journal | 16 | Python | 15,7 | 248 ms | 290 ms | 762 |
| journal | 16 | Rust | 50,0 (3,2x) | 959 ms | 75 ms | 38 |
| stock | 4 | Python | 5,7 | 75 ms | 180 ms | 1.587 |
| stock | 4 | Rust | 9,6 (1,7x) | 76 ms | 498 ms | 0 |
| stock | 16 | Python | 5,6 | 329 ms | 422 ms | 1.445 |
| stock | 16 | Rust | 5,1 (0,9x) | 1.763 ms | 5.019 ms | 61 |

- Integritas data lulus di semua jalan stok, di kedua sisi.
- Error Python: ditolak cepat dengan 508 `could not serialize access`, tidak diulang. Rust mengulang otomatis, jadi
  latensi Rust memuat semua ulangan.
- Memori server: Rust 115-118 MiB, Python 700-729 MiB.
- Waktu satu pengguna (alur beli-jual, run 52176833596): Rust 966 ms, Python 2.330 ms (2,4x).

**Gerbang fase 0 (GRAND-PLAN bagian 4 dan 5) belum lulus.** Targetnya p95 simpan dan submit di bawah 300 ms serta
throughput tulis 3x Python (atau memori sepertiga pada p95 yang sama). `stock` gagal jauh; p95 buat `journal` 16
pengguna juga gagal. GRAND-PLAN menyebut: bila target tidak tercapai, hentikan penulisan ulang menyeluruh. Perbaikan
3.2 dan 3.4 belum dicoba; keputusan gerbang ada di pemilik.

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

**Bench ERPNext** (`bench.yml`, sekitar 10 menit): site sekali pakai, lalu `smoke.py`, scheduler, dan `flow.py` (alur
beli-jual Python vs Rust, harus 0 GAGAL; catatan `old_parent` sudah diketahui).

```powershell
gh workflow run bench.yml --repo harihandika/erpnext-rust --ref <branch>               # sekitar 10 menit
gh workflow run bench.yml --repo harihandika/erpnext-rust --ref <branch> -f load=true  # plus uji beban, sekitar 20 menit
gh run list --repo harihandika/erpnext-rust --limit 6 --json databaseId,headBranch,headSha,workflowName,status,conclusion
gh run view <id> --repo harihandika/erpnext-rust --log > $env:TEMP\run.log
```

Di log beban cari `== Ringkasan beban` dan baris `integritas stok`. Di log bench cari `GAGAL` dan `== Waktu per langkah`.
`FRAPPE_HTTP_TIMING=1` membuat server mencetak waktu per fase permintaan.

## 7. Jebakan yang sudah pernah terjadi

- Perintah PowerShell yang lama atau gabungan kadang terputus (`^C`, "exit code unknown"), terutama `git push` dan `gh`.
  Alihkan output ke file (`cmd /c "git push origin x > %TEMP%\push.log 2>&1"`), lalu cek hasilnya dengan
  `git ls-remote --heads origin` sebelum mengulang.
- `gh run view --log` kadang menghasilkan file kosong, dan `gh run watch` bisa putus. Ulangi, atau polling dengan
  `gh run view <id> --json status,conclusion`.
- Di string PowerShell, backtick adalah karakter escape. Sunting file dengan alat edit, bukan `Replace` di PowerShell.
- Jangan menjalankan langkah yang saling bergantung secara paralel (pernah memicu workflow pada commit lama).
- Setelah push, tunggu CI walau hanya dokumen atau tes: tes goyah pernah lolos sekali lalu gagal di `main`.
- State global per proses (mis. epoch `custom::Cache`) membuat tes paralel saling ganggu. Taruh tes seperti itu di
  berkas sendiri.
- Kegagalan CI tersering: format, clippy (`then_some`, `cloned_ref_to_slice_refs`, `type_complexity`, `Debug` hilang).

## 8. Perilaku Rust yang perlu diketahui sebelum mengubah kode

| Perilaku | Akibat |
|---|---|
| `frappe_http::run` mengulang permintaan bila `Error::Deadlock`, paling banyak 20 kali, jeda acak | Closure operasi bertipe `Fn` dan bisa jalan berkali-kali. Efek di luar database wajib lewat `after_commit`/`after_rollback` |
| `PgPool` menyimpan daftar kolom 10 detik (`COLUMNS_TTL`); tulisan membaca ulang sekali per peminjaman | Pembacaan bisa tertinggal 10 detik dari `bench migrate` |
| `PgStore::find` dengan satu filter `name` di-cache selama transaksi | Dibuang saat tulis, commit, rollback; SQL mentah juga membuangnya |
| `custom::Cache` menyimpan registri Custom Field 10 detik | Perubahan dari Python terlambat paling lama 10 detik |
| Isolasi `REPEATABLE READ`; nomor dokumen dari satu baris `tabSeries` | Penyimpanan serentak berkonflik; ekor latensi p95 buat di 16 pengguna |

## 9. Beda dengan Python yang diketahui

- Rate cadangan stok (`fallback_rate`) tidak dibatasi waktu posting, Python membatasi (lihat 3.2; belum dites).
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
- Cara mengantrikan posting stok (3.4) dan cara mengambil nomor seri (transaksi terpisah berarti nomor bisa bolong).
- Kelanjutan bila gerbang fase 0 tetap gagal.
- Proteksi branch `main`, lingkungan dev tim, [ADR-004](keputusan/ADR-004-float-perhitungan.md) (`f64` atau
  `Decimal`; saran opsi E), target skala, berkas `LICENSE`, dan konsultasi hukum (GRAND-PLAN bagian 9).
