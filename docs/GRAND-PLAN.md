# Grand plan: ERP Rust untuk perusahaan menengah dan besar

**Dibuat:** 25 Des 2026  
**Status:** arah disetujui pemilik. Angka target, jadwal, dan susunan tim masih usulan dan ditinjau di akhir setiap
fase.

Tujuan pemilik:
1. Dipakai di perusahaan sendiri dulu, lalu dijual sebagai produk atau dipakai di perusahaan baru.
2. Skala menengah dan besar, termasuk manufaktur.
3. Dikerjakan tim bersama AI.

Dokumen ini mengatur urutan besar dan syarat lanjut tiap fase. Rincian tugas ada di
[status.json](rencana-kerja/status.json), status sesi terakhir di [HANDOVER.md](HANDOVER.md). Penomoran fase di sini
tidak sama dengan kolom `fase` di `tasks.csv` maupun tahap di ADR-001.

## 1. Kenapa Rust, dan apa yang harus dibuktikan

Rust diharapkan unggul di:
- banyak pengguna bersamaan dengan server dan memori lebih sedikit;
- proses berat di aplikasi: repost stok, MRP, BOM bertingkat, job terjadwal;
- perawatan oleh tim dan AI: tipe statis menangkap banyak kesalahan saat kompilasi;
- pemasangan produk: satu binary.

Rust tidak mempercepat query dan laporan berat. Bagian itu bergantung pada database (index, replika baca, arsip
data).

Calon pasar pertama selain perusahaan sendiri: pengguna ERPNext menengah dan besar yang terhambat kinerja. Skema
databasenya sama, jadi data mereka bisa dipakai tanpa diubah strukturnya. Syaratnya, Rust mendukung database mereka;
bawaan ERPNext adalah MariaDB, sedangkan Rust baru mendukung PostgreSQL.

Semua klaim di atas belum diukur di proyek ini. Fase 0 mengukurnya.

## 2. Prinsip

1. **Gerbang per fase.** Fase berikutnya dimulai bila gerbang fase sebelumnya lulus. Bila gagal, berhenti atau ubah
   arah sebelum biaya bertambah.
2. **Angka benar dulu, baru cepat.** Setiap alur dibandingkan dengan ERPNext Python lewat golden test
   (`tools/golden/`) dan uji banding bench (`tools/bench/flow.py`).
3. **Port yang dipakai saja.** Modul yang belum dibutuhkan tetap dilayani Python.
4. **AI menulis dan menguji, manusia menyetujui.** Merge ke `main` hanya lewat PR dengan CI hijau dan review manusia.
5. **Database bersama dulu** ([ADR-001](keputusan/ADR-001-database.md)). Skema baru menyusul setelah Python
   dimatikan.

## 3. Posisi sekarang (25 Des 2026)

1.517 tugas: 230 selesai, 370 dikerjakan, 917 belum. Sisa 4.139 dari 4.654 poin (tugas yang sedang dikerjakan
dihitung penuh).

| Modul | Selesai | Dikerjakan | Belum | Poin sisa |
|---|---|---|---|---|
| Accounts | 60 | 152 | 168 | 1.103 |
| Stock | 23 | 127 | 144 | 961 |
| Manufacturing | 5 | 0 | 146 | 523 |
| Selling | 5 | 7 | 78 | 231 |
| Mesin transaksi | 17 | 21 | 2 | 218 |
| Setup | 9 | 16 | 61 | 180 |
| Buying | 5 | 4 | 55 | 143 |
| Assets | 3 | 0 | 51 | 140 |
| Projects | 12 | 7 | 33 | 110 |
| CRM | 22 | 15 | 41 | 107 |
| Subcontracting | 1 | 0 | 26 | 102 |
| Frappe Framework | 29 | 10 | 7 | 101 |
| Lainnya (11 modul kecil) | 39 | 11 | 105 | 220 |

Sudah ada: inti framework, mesin transaksi, dasar Accounts dan Stock, dan mapper order. Alur beli-jual (order sampai
pembayaran, lalu dibatalkan) sama dengan Python di bench `main`: 155 pemeriksaan ok, 0 GAGAL.

Uji kinerja dan beban sudah dimulai (28 Des). **Gerbang fase 0 belum lulus**: transaksi stok yang berebut satu item
jauh di atas target. Angka dan tugas berikutnya ada di [HANDOVER.md](HANDOVER.md).

Belum ada: uji dengan data produksi, UI baru, Manufacturing, multi-tenant, MariaDB.

## 4. Target skala (usulan)

Ganti dengan angka perusahaan pemilik di fase 0.

| | Menengah | Besar |
|---|---|---|
| Pengguna aktif bersamaan | 50–200 | 200–2.000 |
| Transaksi per hari | 5.000–50.000 | lebih dari 50.000 |
| Baris ledger (GL, Stock Ledger) | puluhan juta | ratusan juta |
| Company dan cabang | 1–5 | banyak, dengan konsolidasi |

Target kinerja awal, ditetapkan ulang setelah pengukuran pertama:
- Simpan dan submit dokumen transaksi: p95 di bawah 300 ms, tanpa repost.
- Throughput tulis minimal 3 kali Python, atau memori paling banyak sepertiga Python pada p95 yang sama. Pembanding:
  Python dengan jumlah worker yang disetel wajar, di server dan database yang sama.
- Repost stok dan MRP: diukur di fase 0, targetnya ditetapkan sesudahnya.

## 5. Fase

Durasi adalah perkiraan kasar untuk tim di bagian 6 dan belum berdasarkan pengukuran. Hitung ulang di akhir fase 0
dari poin selesai per bulan. Perkiraan total sampai produk pertama dijual (fase 0 sampai 4): 1,5 sampai 3 tahun.

### Fase 0: fondasi tim dan bukti kecepatan (1–2 bulan)

1. Gabungkan branch yang menunggu. **Selesai** (25 sampai 28 Des; di remote hanya ada `main`).
2. Lingkungan kerja tim: dev container, mesin cloud, atau pengecualian antivirus dari IT, karena antivirus laptop
   kantor memblokir cargo. Proteksi branch `main` di GitHub: wajib PR, CI hijau, satu review.
3. Putuskan [ADR-004](keputusan/ADR-004-float-perhitungan.md). Saran: opsi E.
4. Ukur kinerja Rust vs Python di mesin yang sama:
   - pembangkit data besar (mis. 1 juta baris Stock Ledger, 100 ribu invoice);
   - waktu per langkah alur `flow.py`;
   - uji beban banyak pengguna (mis. k6 atau Locust): throughput, p95, CPU, memori, koneksi database;
   - repost stok dan job terjadwal.
5. Observabilitas dasar: log terstruktur, metrik, tracing, slow query log PostgreSQL.
6. Lisensi dan merek (bagian 9): tambahkan berkas `LICENSE` sesuai `license = "GPL-3.0-only"` di `Cargo.toml`, dan
   konsultasikan model penjualan dengan ahli hukum.

**Gerbang:** target kinerja bagian 4 tercapai, dan uji banding tetap 0 GAGAL. Bila tidak tercapai, hentikan penulisan
ulang menyeluruh. Pakai dananya untuk menyetel ERPNext Python (index, query, worker, PostgreSQL) dan port hanya bagian
yang terbukti lambat.

### Fase 1: inti yang benar dan tahan beban (3–6 bulan)

Cakupan: Accounts, Stock, Buying, Selling, mesin transaksi, dan Setup yang dibutuhkan alur itu.

1. Tutup celah alur: pajak, termin pembayaran, uang muka, retur, tagihan yang hanya menunjuk order (pembagian FIFO),
   multi mata uang, serial dan batch, landed cost, posting mundur, repost antar gudang.
2. Tambah skenario bench untuk tiap celah di atas, dan golden test laporan utama (General Ledger, Trial Balance, Stock
   Balance, Accounts Receivable dan Payable).
3. Konkurensi: pembayaran bersamaan ke invoice yang sama, banyak pengguna memakai stok item yang sama, antrian repost.
4. Uji banding dengan salinan database perusahaan pemilik, dengan data pribadi dianonimkan.
5. Kompatibilitas API: Float dan Currency dikirim sebagai angka (sekarang teks), dan kolom teks kosong `""` ikut
   dikirim.
6. Framework yang wajib untuk dipakai sendiri: login dan sesi di Rust (sekarang sesi disimpan Python di Redis),
   `msgprint`, `run_doc_method`, email (Communication), print format (Jinja), `make_mapped_doc` dan `map_docs`,
   penomoran autoincrement.
7. Keamanan: audit log, uji permission, rate limit, pemeriksaan dependensi (`cargo audit`, `cargo deny`).

**Gerbang:** alur inti sama dengan Python pada data nyata, uji beban skala menengah lulus, dan ahli akuntansi
menyetujui hasil uji banding.

### Fase 2: UI baru dan pilot internal (4–8 bulan, mulai di akhir fase 1)

1. Spike dua minggu, lalu ADR-006 teknologi UI. Kandidat: React + TypeScript, Vue, Svelte, Rust/WASM. Kriteria:
   tenaga kerja di Indonesia, kecepatan membuat form dan list, dan tipe yang dibangkitkan dari metadata DocType.
2. API untuk UI baru, dengan tipe dari metadata DocType (mis. OpenAPI).
3. Layar inti: list, form, laporan, dashboard; gudang dengan scan barcode di tablet atau ponsel; pembelian;
   penjualan; kas dan bank.
4. Pilot di satu cabang atau gudang perusahaan pemilik, berjalan paralel dengan ERPNext di database yang sama. Desk
   Frappe tetap dipakai untuk modul lain ([ADR-005](keputusan/ADR-005-frontend.md)).
5. Pelatihan, umpan balik, dan dokumentasi pengguna.

**Gerbang:** satu tutup buku bulanan di pilot dengan angka sama dengan Python, dan pengguna pilot mau memakai UI
baru.

### Fase 3: manufaktur (6–12 bulan)

Cakupan sesuai yang dipakai pemilik: BOM, Work Order, Job Card, Routing dan Workstation, Production Plan, MRP,
Subcontracting, Quality Inspection.

1. Port dengan golden test dan bench alur produksi: order, rencana, work order, konsumsi bahan, barang jadi, HPP.
2. Optimasi bagian yang paling diuntungkan Rust: MRP, BOM bertingkat, perencanaan kapasitas.
3. UI lantai produksi, misalnya Job Card di tablet.

**Gerbang:** satu lini produksi pemilik berjalan di sistem baru, dan HPP sama dengan Python.

### Fase 4: produk (6–12 bulan, sebagian paralel dengan fase 3)

1. Multi-tenant: tenant ditentukan dari header `Host`; database atau skema per tenant; provisioning; backup dan
   restore per tenant.
2. Operasional: container, deploy otomatis, PostgreSQL dengan replika dan point-in-time recovery, pgbouncer, replika
   baca untuk laporan, monitoring dan alert.
3. Skala besar: arsip data lama, partisi tabel ledger bila aman untuk skema bersama, cache laporan.
4. Onboarding: setup wizard; impor data dari ERPNext, Excel, atau ERP lain; bagan akun Indonesia.
5. Lokalisasi Indonesia: bahasa, e-Faktur dan e-Bupot lewat Coretax DJP, PPh, laporan pajak. Verifikasi dengan
   konsultan pajak.
6. Keamanan dan kepatuhan untuk perusahaan besar: UU 27/2022 tentang Pelindungan Data Pribadi, uji penetrasi, SSO
   (OIDC atau SAML), 2FA, backup terenkripsi.
7. HR dan payroll (PPh 21, BPJS) tidak ada di ERPNext; Frappe memisahkannya ke app `frappe/hrms`. Putuskan dibuat,
   diintegrasikan, atau tidak ditawarkan.
8. Pembeda produk setelah pilot: dashboard real-time, perencanaan produksi cepat, dan fitur AI bila diminta pengguna
   (baca faktur, ramalan permintaan, tanya data dengan bahasa biasa, deteksi transaksi janggal).

**Gerbang:** pelanggan pertama di luar perusahaan pemilik, atau satu perusahaan baru, berjalan stabil selama satu
periode tutup buku.

Catatan untuk perusahaan baru: sampai fase 5, modul yang belum diport tetap dijalankan ERPNext Python. Paket untuk
mereka berisi dua runtime, jadi biaya operasionalnya lebih tinggi.

### Fase 5: lepas dari Python (12 bulan atau lebih, setelah produk berjalan)

1. Semua yang dipakai pelanggan ada di Rust; Python dimatikan per tenant.
2. Skema baru (ADR-001 tahap 2): primary key angka atau UUID, foreign key, tipe kolom tepat, partisi.
3. Perhitungan pindah ke `Decimal` (ADR-004); golden test menunjukkan field yang berubah.
4. Modul lain sesuai permintaan: Assets, Projects, CRM, Support.

## 6. Tim dan cara kerja dengan AI

| Peran | Jumlah (usulan) | Tanggung jawab |
|---|---|---|
| Pemilik produk | 1 | prioritas, keputusan gerbang dan ADR |
| Ahli akuntansi dan pajak | 1, bisa paruh waktu | memeriksa GL, pajak, HPP; menyetujui hasil uji banding |
| Engineer Rust | 2–3 | review dan merge PR, arsitektur, konkurensi, kinerja |
| Engineer frontend | 1–2, mulai fase 2 | UI baru |
| QA dan DevOps | 1 | bench, uji beban, CI, deploy |
| AI (Kiro dan sub-agent) | - | port per tugas, tes, golden test, perbaikan CI, catatan sesi |

Kecepatan tim dibatasi kapasitas review manusia, bukan kecepatan AI menulis kode. PR yang kecil membuat review cepat.

Aturan kerja:
1. Satu tugas `status.json`, atau kelompok kecil tugas yang berkaitan, per branch dan per PR.
2. Setiap PR dari AI membawa tes, catatan sesi `docs/sesi/<branch>.md`, dan usulan status.
3. Merge ke `main`: CI hijau (fmt, clippy `-D warnings`, tes memori dan PostgreSQL) dan review satu engineer. Bila
   angka Accounts atau Stock berubah, ahli akuntansi ikut menyetujui.
4. Perubahan angka wajib dibuktikan dengan golden test atau skenario bench.
5. Keputusan arsitektur ditulis sebagai ADR di `docs/keputusan/`.
6. Setiap sesi AI diakhiri dengan memperbarui `HANDOVER.md` dan `status.json`.
7. Setiap modul punya pemilik manusia, supaya tim memahami kode yang ditulis AI.
8. Acuan ERPNext dikunci ke commit `d3b730007`. Sinkronkan dengan upstream secara terjadwal (mis. per kuartal) dan
   catat perubahannya.

## 7. Ukuran yang dipantau

| Ukuran | Sumber | Dipakai untuk |
|---|---|---|
| Jumlah GAGAL uji banding | bench `flow.py`, golden test | gerbang setiap fase |
| Throughput, p95, memori vs Python | uji beban fase 0 | gerbang fase 0, cek regresi |
| Poin selesai per bulan | `status.json` | menghitung ulang jadwal |
| Selisih angka dan insiden | pilot fase 2 | gerbang fase 2 |

## 8. Risiko

| Risiko | Akibat | Penanganan |
|---|---|---|
| Rust tidak cukup lebih cepat | Investasi tidak kembali | Gerbang fase 0 |
| Angka beda dengan Python | Laporan keuangan salah | Golden test, bench, persetujuan ahli akuntansi, pilot paralel |
| Ruang lingkup membengkak | Tidak pernah selesai | Port yang dipakai saja, gerbang per fase |
| Tim tidak memahami kode AI | Sulit dirawat | Review wajib, pemilik per modul |
| ERPNext upstream berubah | Acuan bergeser | Commit acuan dikunci, sinkron terjadwal |
| Dua runtime selama transisi | Operasional rumit | Deploy terdokumentasi, monitoring keduanya |
| Lisensi GPLv3 dan merek | Model penjualan terbatas | Konsultasi hukum di fase 0 |

## 9. Legal dan bisnis (perlu ahli hukum)

- **Lisensi.** ERPNext berlisensi GPLv3 (`license.txt` di repo ERPNext). Proyek ini menerjemahkan logika ERPNext dan
  menyalin JSON DocType-nya, dan `Cargo.toml` sudah menyatakan `GPL-3.0-only`. Berkas `LICENSE` belum ada di repo.
  - GPLv3 membolehkan menjual.
  - Pembeli versi on-premise berhak mendapat source code dan boleh membagikannya.
  - Layanan SaaS tidak wajib membuka kode, karena GPLv3 bukan AGPL.
  - Frappe Framework berlisensi MIT.
- **Merek.** Menurut `TRADEMARK_POLICY.md` di repo ERPNext, nama dan logo ERPNext milik Frappe Technologies dan tidak
  boleh menjadi bagian nama produk, layanan, domain, atau perusahaan komersial. Produk butuh nama sendiri.
- **Data pribadi.** UU 27/2022 berlaku untuk data pelanggan dan karyawan.
- **Pajak.** Aturan PPN dan PPh serta integrasi Coretax bisa berubah; libatkan konsultan pajak.
- **Model bisnis.** Harga (langganan atau lisensi), kontrak, layanan dukungan, dan mitra implementasi.

## 10. Keputusan yang perlu diambil

| Keputusan | Kapan | Saran |
|---|---|---|
| ADR-004: `f64` atau `Decimal` | fase 0 | opsi E |
| Target skala dan kinerja (bagian 4) | fase 0 | pakai angka perusahaan pemilik |
| Susunan tim (bagian 6) | fase 0 | - |
| Lisensi dan model jual | fase 0 | konsultasi hukum |
| ADR-006: teknologi UI | awal fase 2, setelah spike | - |
| Cakupan manufaktur | sebelum fase 3 | fitur yang dipakai pemilik |
| Dukungan MariaDB | fase 4 | perlu bila menyasar pengguna ERPNext yang sudah ada; untuk perusahaan baru cukup PostgreSQL |
| Multi-tenant: database atau skema per tenant | fase 4 | - |
| HR dan payroll | fase 4 | - |

## 11. Langkah pertama untuk sesi berikutnya

Lihat bagian 3 "Tugas berikutnya" di [HANDOVER.md](HANDOVER.md). Butir 2, 3, dan 6 fase 0 butuh keputusan pemilik.
