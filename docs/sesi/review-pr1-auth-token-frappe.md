# Verifikasi HMAC-SHA256 untuk `api_secret` User (Frappe PR #50024) dan kunci commit Frappe di bench

PR #1 membuat `validate_api_key_secret` (`crates/frappe_core/src/auth.rs`) membaca baris `__Auth` dengan
`encrypted = 0` untuk `User.api_secret`, menghitung HMAC-SHA256 dengan byte UTF-8 teks `encryption_key` sebagai
kunci, lalu membandingkan hex huruf kecil dengan `same_secret`. Bila baris hash tidak ada, Rust memakai jalur Fernet
lama supaya situs yang belum memperbarui atau memigrasi Frappe tetap bisa memakai token. `bench.yml` mengunci Frappe
ke `0edf273d00`, yang sudah memuat PR #50024, dan memeriksa HEAD-nya. Tes regresi ditulis lebih dulu, terbukti merah
sebelum perbaikan dan hijau sesudahnya; CI (memori dan PostgreSQL 18) dan bench (155 ok, 0 GAGAL) lulus di head
`3a4c683`.

Perlu diperhatikan: (1) fallback Fernet membuat Rust menerima secret yang ditolak Frappe terbaru, dan sejak 28 Des
2026 Frappe `version-15` dan `version-16` juga sudah memakai hash tanpa fallback, sehingga "situs lama" sekarang
berarti situs yang belum update atau belum `bench migrate` (terkonfirmasi); (2) bila `encryption_key` tidak ada atau
kosong, Rust menjawab 417 `ValidationError` sedangkan Python 401 (terkonfirmasi); (3) kunci commit Frappe
menghilangkan peringatan dini terhadap perubahan Frappe `develop` (terkonfirmasi, trade-off yang disengaja).

**Putusan**: SETUJU DENGAN CATATAN (Verdict: APPROVED, tidak ada temuan BLOKIR)

## Gambaran besar

Jalur hash memakai rumus `hash_api_secret` dan `check_api_secret` Frappe: kunci HMAC adalah teks `encryption_key` apa
adanya, termasuk padding `=`, dan hasilnya hex huruf kecil. Vektor di `crates/frappe_core/tests/api_auth.rs:15`
cocok saat saya hitung ulang dengan Python, sedangkan kunci hasil decode base64 atau tanpa padding memberi hash lain,
jadi tes ini membedakan tafsir kunci. Begitu baris hash ada, keputusannya final: hash salah, kosong, atau bukan hex
ditolak tanpa mencoba Fernet. Di PostgreSQL, primary key `(doctype, name, fieldname)` membuat hash dan Fernet tidak
bisa ada bersamaan, jadi kasus "dua baris" hanya ada di `MemoryStore`.

Fallback Fernet adalah satu-satunya beda perilaku autentikasi yang disengaja. Frappe `develop` (`0edf273d00`),
`version-16`, dan `version-15` memeriksa User hanya lewat `check_api_secret`, yang menolak baris Fernet, sedangkan
Rust menerimanya bila baris hash tidak ada. Penyerang tetap butuh secret yang benar, jadi ini bukan celah masuk,
tetapi token yang sama di database yang sama bisa dijawab 200 oleh Rust dan 401 oleh Python. Ini perlu persetujuan
pemilik secara eksplisit, atau fallback dibatasi ke situs yang `tabPatch Log`-nya belum memuat patch
`hash_user_api_secrets`.

User nonaktif, `api_key` yang tidak dikenal, dan secret kosong ditolak seperti di Python. Bedanya muncul saat
`encryption_key` tidak ada atau berupa teks kosong: Python membuat kunci baru (atau memakai teks kosong sebagai kunci
HMAC) lalu memutuskan dari hasil HMAC, sedangkan Rust menjawab 417 dengan pesan konfigurasi ke klien yang belum login.

Kunci commit di `bench.yml` benar dan tidak melemahkan uji banding: `0edf273d00` ada di riwayat `develop` dan memuat
merge PR #50024, HEAD diperiksa dan dicetak di log, `tools/bench/*` tidak berubah, dan jumlah cek tetap 155 (34 smoke,
121 alur beli-jual) di site yang sama untuk Python dan Rust. Yang hilang adalah deteksi otomatis bila Frappe
`develop` berubah lagi; pilot dan dependensi Python juga masih tidak dikunci.

Dependensi dan kerahasiaan tidak bermasalah. `hmac 0.12.1` dan `sha2 0.10.9` sama-sama memakai `digest 0.10.7`;
`hmac 0.13` dan `sha2 0.11` hanya masuk lewat `postgres-protocol`, `Cargo.lock` tidak mendapat paket baru, dan
`tools/gen_docs.py` ikut diubah. Secret tidak masuk log atau pesan error, nilai tes adalah nilai rekaan ditambah kunci
contoh spesifikasi Fernet, dan log bench tidak mencetak token. Perbandingan memakai `same_secret` yang tidak
bercabang menurut isi, dan karena yang dibandingkan dua keluaran HMAC, selisih waktu tidak membantu menebak secret.

<details>
<summary>Temuan (6): 0 BLOKIR, 1 PENTING, 5 KECIL</summary>

1. **PENTING: Fallback Fernet menerima secret yang ditolak Frappe terbaru** (`crates/frappe_core/src/auth.rs:156-166`,
   terkonfirmasi). Frappe `develop`, `version-16`, dan `version-15` menolak baris Fernet untuk User sejak 28 Des 2026,
   sedangkan Rust menerimanya bila baris hash tidak ada. Minta persetujuan eksplisit pemilik dan tulis kondisinya,
   termasuk backport v15 dan v16, di HANDOVER bagian 9; atau batasi fallback ke situs yang `tabPatch Log`-nya belum
   memuat `frappe.patches.%.hash_user_api_secrets`.
2. **KECIL: 417 alih-alih 401 bila `encryption_key` tidak ada atau kosong** (`auth.rs:158` lewat `auth.rs:35-41`;
   tes `crates/frappe_core/tests/api_auth.rs:222-231`, terkonfirmasi). Python menjawab 401 tanpa pesan, Rust mengirim
   417 dengan pesan konfigurasi ke klien anonim. Di jalur hash, kembalikan `rejected()` bila kunci tidak ada, lalu
   sesuaikan tesnya.
3. **KECIL: Pin Frappe tanpa prosedur pembaruan atau canary** (`.github/workflows/bench.yml:30`, `:93`, `:105-107`,
   terkonfirmasi). Tulis kapan dan bagaimana `FRAPPE_COMMIT` dinaikkan, dan pertimbangkan run terjadwal ke `develop`
   yang bukan gerbang; pilot (`bench.yml:91`) masih diambil dari rilis `latest`.
4. **KECIL: Kasus kunci situs yang belum diuji** (`crates/frappe_core/tests/api_auth.rs`, terkonfirmasi). Tambahkan
   tes jalur hash dengan `encryption_key` yang bukan kunci Fernet valid (Python tetap menerima) dan dengan
   `encryption_key` kosong, termasuk status HTTP-nya.
5. **KECIL: Komentar `validate_api_key_secret` belum diperbarui** (`auth.rs:135`, terkonfirmasi). Komentar masih
   menggambarkan perbandingan langsung; tulis urutan hash lalu Fernet.
6. **KECIL: HANDOVER akan basi setelah merge** (`docs/HANDOVER.md:23`, `:29`, `:36`, `:163`, `:187-188`,
   terkonfirmasi). Ganti "Di `auth-token-frappe`" dengan acuan tetap, perbarui daftar cabang (remote kini juga punya
   `laporan-stok-terbatas`, `uji-laporan-stok`, `usulan-antrean-stok`), dan sebut backport v15/v16 di bagian 9 serta
   di `docs/sesi/auth-token-frappe.md:17`.

</details>

<details>
<summary>Rincian</summary>

### Urutan hash lalu Fernet di `validate_api_key_secret`

```text
Authorization: token K:S  atau  Basic base64(K:S)
  |
  K atau S kosong ------------------------------------------> 401
  |
  User enabled=1 dengan api_key=K? -- tidak ---------------> 401
  | ya
  __Auth(User, user, api_secret, encrypted=0) ada?
  | ya                                   | tidak  (Python: bandingkan "" -> 401)
  v                                      v
  encryption_key ada? -- tidak --> 417   __Auth encrypted=1 ada dan tidak kosong? -- tidak --> 401
  | ya                                   | ya
  hex(HMAC(teks kunci, S)) == hash?      kunci ada dan format Fernet? -- tidak --> 417
  | ya -> user   | tidak -> 401          | ya
                                         decrypt == S? -- ya --> user, selain itu 401
```

Cabang kanan seluruhnya tidak ada di Frappe terbaru untuk User; di sana tidak adanya baris hash langsung berakhir
401. Kedua node 417 juga tidak ada di Python: kunci yang hilang dibuat baru, kunci berformat salah berakhir sebagai
401. Di luar dua titik itu, jalur Rust sama dengan `validate_api_key_secret` di `frappe/auth.py` `0edf273d00`.

### Fallback Fernet versus Frappe `develop`, `version-16`, dan `version-15`

Frappe `0edf273d00` memakai `if doctype == "User": is_valid_secret = check_api_secret(docname, api_secret)`, dan
`check_api_secret` hanya membaca baris `encrypted = 0`. PR #50024 di-backport ke `version-16` (`f224552689`,
28 Des 19:37 UTC) dan `version-15` (`98ae16ad87`, 28 Des 20:19 UTC) dengan fungsi yang sama. Patch migrasinya
bernama `frappe.patches.v17_0.hash_user_api_secrets` di `develop` dan `version-16`, dan
`frappe.patches.v16_0.hash_user_api_secrets` di `version-15`. Patch di `develop` mengganti setiap baris Fernet yang
bisa didekripsi dan membiarkan yang tidak bisa; baris sisa itu juga gagal didekripsi Rust dengan kunci yang sama.
`User._save_passwords` di `develop` selalu menulis hash, dan Rust tidak punya jalur tulis `api_secret`: User tidak
terdaftar sebagai controller Rust, jadi dengan upstream tulisan User diteruskan ke Python.

Dengan begitu, Rust menerima dan Python menolak hanya pada keadaan berikut: kode Frappe sudah diperbarui tetapi patch
belum jalan, backup dari sebelum update dipulihkan dan belum di-migrate, atau aplikasi lain menulis Fernet langsung
dengan `set_encrypted_password("User", ..., "api_secret")`. Pada keadaan pertama, semua integrasi gagal di :8000
tetapi tetap jalan di :8001, sehingga masalah migrasi tertutup bila klien memakai Rust. HANDOVER bagian 9
(`docs/HANDOVER.md:187-188`) mencatat beda ini sebagai dukungan "situs lama", tanpa menyebut backport v15 dan v16.

Bila pemilik ingin sama persis di kedua versi, fallback bisa dibatasi ke situs yang `tabPatch Log`-nya belum memuat
`frappe.patches.%.hash_user_api_secrets`. Situs lama tetap jalan seperti Python lama, dan situs yang sudah migrate
menolak Fernet seperti Python baru. Hasil baca Patch Log bisa di-cache per proses seperti `custom::Cache`.

### `encryption_key` tidak ada atau kosong: 417 di Rust, 401 di Python

Di Python, `get_encryption_key()` membuat kunci Fernet baru dan menulisnya ke `site_config.json` bila kunci tidak
ada. HMAC dengan kunci baru tidak cocok dengan hash lama, jadi hasilnya 401 tanpa pesan. Bila `"encryption_key": ""`,
`"encryption_key" in frappe.local.conf` bernilai benar sehingga teks kosong dipakai sebagai kunci HMAC, dan hash yang
dibuat dengan konfigurasi yang sama tetap cocok. Rust memanggil `encryption_key(conf)?` (`auth.rs:158`), yang menolak
kunci kosong dan kunci yang tidak ada (`auth.rs:35-41`). `error_response_with` lalu mengirim 417 dengan
`_server_messages` berisi `encryption_key tidak ada di site_config.json` ke klien anonim.

Dua-duanya gagal tertutup, tetapi status HTTP berbeda dan Rust membuka keadaan konfigurasi server. Perilaku ini sudah
ada di jalur Fernet sebelum PR, dan PR memperluasnya ke jalur hash; `wrong_encryption_key_never_matches`
(`api_auth.rs:222-231`) menguncinya untuk kedua jalur. Rust sengaja tidak menulis `site_config.json` (`auth.rs:9-11`)
dan itu bisa tetap begitu: mengembalikan `rejected()` di jalur hash saat kunci tidak ada memberi hasil yang sama
dengan Python tanpa menulis apa pun.

### Kunci commit Frappe di `bench.yml`

`gh api repos/frappe/frappe/compare/1db7a005f7...0edf273d00` memberi `ahead 275, behind 0`, dan
`compare/0edf273d00...develop` memberi `ahead 6, behind 0`, jadi commit kunci memuat merge PR #50024 dan berada di
`develop`. Bench 52884820070 (`54a9b9a`, sebelum perbaikan) dan 52889214468 (`3a4c683`) sama-sama mencetak
`Frappe HEAD: 0edf273d007d9172ddb559c38079b4c13c2aa124`; yang pertama 32 GAGAL, yang kedua 155 ok dan 0 GAGAL.
Langkahnya diawali `set -eo pipefail` (`bench.yml:81`), jadi HEAD yang berbeda menghentikan job, dan perubahan
`bench.yml` memicu bench saat di-push ke `main` (`bench.yml:13-17`).

Yang masih tidak dikunci: pilot dari `releases/latest` (`bench.yml:91`), skrip pemasang `uv`, dan dependensi Python
yang di-resolve saat pemasangan, jadi bench masih bisa merah tanpa perubahan repo, walau lebih jarang. Kunci ini juga
berarti perubahan besar berikutnya di Frappe `develop` baru terlihat ketika seseorang menaikkan `FRAPPE_COMMIT`,
padahal situs sungguhan memperbarui Frappe dengan jadwalnya sendiri. HANDOVER belum menulis kapan dan bagaimana
`FRAPPE_COMMIT` dinaikkan. Run terjadwal ke `develop` yang bukan gerbang, atau input `workflow_dispatch` untuk ref
Frappe, akan mengembalikan peringatan dini itu.

### Bukti tes: vektor Python, merah lalu hijau, dan celahnya

Tes baru mencakup token dan Basic dengan hash, secret salah atau tidak ada, user nonaktif, hash rusak yang tidak jatuh
ke Fernet, kunci situs salah atau hilang di kedua jalur, dan 200 serta 401 `{"exc_type": "AuthenticationError"}` lewat
router (`api_auth.rs:107-146`, `api_auth.rs:210-234`, `crates/frappe_http/tests/resource_http.rs:287-303`). CI
52884645249 di `54a9b9a` gagal tepat di ketiga tes baru, dan CI 52889049566 serta 52897432353 di `3a4c683`
meluluskannya di langkah memori dan PostgreSQL. Vektor memuat byte di bawah `0x10` (`0d`, `03`), jadi padding nol pada
format hex ikut teruji. Bukti kesamaan yang paling kuat ada di bench: `tools/bench/prepare.py` memanggil
`generate_keys("Administrator")` di Frappe terbaru, lalu smoke dan alur beli-jual memakai secret 64 karakter hasilnya
ke Rust di PostgreSQL.

Tidak diuji: jalur hash dengan `encryption_key` yang bukan kunci Fernet valid (Python menerima karena HMAC tidak
memeriksa format; Rust juga, tetapi tidak ada tes yang mengunci ini, padahal jalur Fernet menolak kunci seperti itu
dengan 417); `encryption_key` berupa teks kosong; dan status 417 di lapisan HTTP. Tes `MemoryStore` untuk dua baris
hanya menjaga aturan di kode, karena keadaan itu tidak bisa terjadi di PostgreSQL.

### Dokumen dan komentar

Komentar `validate_api_key_secret` (`auth.rs:135`) masih menulis bahwa `api_secret` di `__Auth` harus "sama", padahal
kodenya sekarang memeriksa hash lalu Fernet. `docs/HANDOVER.md` menulis keadaan cabang yang akan basi begitu PR
digabung: "Di `auth-token-frappe`" (`:23`, `:163`), "belum digabung ke `main`" (`:29`), dan "Cabang yang tersisa:
`main` dan `auth-token-frappe`" (`:36`), padahal remote sekarang juga punya `laporan-stok-terbatas`,
`uji-laporan-stok`, dan `usulan-antrean-stok`. Komentar `bench.yml:29` menyebut nilainya sama dengan "Sumber acuan"
HANDOVER, jadi baris `:23` sebaiknya menyebut commit Frappe sebagai acuan tetap, bukan sebagai keadaan cabang.

</details>

<details>
<summary>Peta berkas</summary>

- `crates/frappe_core/src/auth.rs`: jalur hash HMAC-SHA256, fallback Fernet bila baris hash tidak ada, dokumentasi
  modul.
- `crates/frappe_core/tests/api_auth.rs`: vektor Python, tes hash, tes hash tidak jatuh ke Fernet, tes kunci salah
  dan hilang untuk kedua jalur.
- `crates/frappe_http/tests/resource_http.rs`: `app_with_secret` dan tes HTTP 200 atau 401 dengan hash.
- `Cargo.toml`, `tools/gen_docs.py`, `crates/frappe_core/Cargo.toml`, `Cargo.lock`: dependensi `hmac 0.12`.
- `.github/workflows/bench.yml`: `FRAPPE_COMMIT` dan pemeriksaan HEAD Frappe.
- `docs/HANDOVER.md`, `docs/sesi/auth-token-frappe.md`: keadaan, bukti sebelum dan sesudah, beda dengan Python.
- `data/tasks.json`, `docs/rencana-kerja/README.md`, `status.json`, `tasks.csv`: catatan FRM-05-001.

Diff lengkap: `git -C C:\Users\danar\Project\2026\erpnext-rust-wt\review-pr1 diff origin/main...HEAD`.

</details>

<details>
<summary>Perintah dan bukti</summary>

- `git -C <worktree> diff origin/main...HEAD` (dan `--stat`): 14 berkas; `tools/bench/*` tidak berubah.
- `git -C <worktree> diff --exit-code 54a9b9a 1ba30e3 -- ':(glob)crates/*/tests/**' .github/workflows tools/bench`:
  kode keluar 0, jadi bukti sebelum dan sesudah memakai tes dan workflow yang sama.
- `gh api repos/frappe/frappe/contents/frappe/utils/password.py?ref=<ref>` dan `frappe/auth.py` untuk `0edf273d00`,
  `develop`, `version-16`, `version-15`; `gh api repos/frappe/frappe/pulls/50024` (diff, berkas, merge
  `1db7a005f7`); `gh api "repos/frappe/frappe/commits?path=frappe/utils/password.py&sha=version-16"` dan
  `version-15`; `frappe/patches.txt` per ref.
- `gh api repos/frappe/frappe/compare/1db7a005f7...0edf273d00` (ahead 275, behind 0) dan
  `compare/0edf273d00...develop` (ahead 6, behind 0).
- `python -I %TEMP%\pr1review\verify_vector.py`: kunci teks memberi
  `fa65d31c79de1a6b8a0d5b2c03f9933197f4feb069885845d273641e4f5d4718` (cocok), kunci hasil decode base64 memberi
  `82037aa3...0221c4`, kunci tanpa padding memberi `401fe07f...881d3d`; `hmac.compare_digest("", hash)` bernilai
  salah.
- Pembacaan `Cargo.lock`: `frappe-core` memakai `hmac 0.12.1` dan `sha2 0.10.9` (`digest 0.10.7`).
- `cargo fmt --all --check` di worktree: kode keluar 0.
- `gh run list --repo harihandika/erpnext-rust --branch auth-token-frappe --limit 6`: CI 52897432353 dan 52889049566
  serta bench 52889214468 di `3a4c683` sukses; bench 52884820070 di `54a9b9a` gagal.
- `gh run view 52889214468 --log`: 155 baris `ok`, 0 `GAGAL`, `Frappe HEAD` sesuai, tidak ada token tercetak.
- `gh run view 52884820070 --log`: SHA Frappe sama, 32 `GAGAL` termasuk `list Quality Goal oleh Rust`.
- `gh run view 52884645249 --log-failed`: tiga tes baru gagal di kode lama.
- `gh run view 52897432353 --log`: tiga tes baru dan `wrong_encryption_key_never_matches` lulus di kedua langkah.
- `gh pr view 1 --repo harihandika/erpnext-rust`: belum ada review manusia; ringkasan Codex tanpa temuan.
- `git -C <worktree> ls-remote --heads origin`: cabang remote saat review.

</details>
