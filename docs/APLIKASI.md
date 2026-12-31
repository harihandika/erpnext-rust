# Aplikasi ini apa

Penjelasan untuk pembaca yang belum tahu apa pun tentang proyek ini. Keadaan terbaru dan tugas berikutnya ada di
[HANDOVER.md](HANDOVER.md), arah jangka panjang di [GRAND-PLAN.md](GRAND-PLAN.md).

## 1. Singkatnya

Ini **penulisan ulang backend ERPNext ke Rust**, dikerjakan bertahap.

- **ERP** adalah sistem pencatatan operasional perusahaan: pembelian, penjualan, gudang, akuntansi, produksi.
- **ERPNext** adalah ERP sumber terbuka berbahasa Python, dibangun di atas **Frappe Framework**.
- Proyek ini menghasilkan server `erpnext-server` yang memakai database yang sama dengan ERPNext dan mengambil alih
  pekerjaan server Python sedikit demi sedikit.

Yang perlu dipahami sejak awal:

- Ini **server API**, belum punya tampilan sendiri. Layar masih memakai desk Frappe yang dilayani Python. UI baru
  direncanakan ([ADR-005](keputusan/ADR-005-frontend.md)), belum dibuat.
- Ia **belum bisa berdiri sendiri**. Ia butuh instalasi ERPNext (bench Frappe) dengan PostgreSQL di sebelahnya.
- Ia **belum siap produksi**. Belum pernah diuji dengan data perusahaan sungguhan.

Alasan memakai Rust: melayani lebih banyak pengguna dengan server lebih kecil, dan mempercepat proses berat. Klaim ini
sedang diuji (fase 0), dan belum terbukti untuk transaksi stok yang berebut.

Pemilik ingin memakainya di perusahaan sendiri, lalu menjualnya, untuk skala menengah dan besar termasuk manufaktur.

## 2. Cara kerjanya

```mermaid
flowchart LR
  browser[Desk Frappe / klien API] --> rust[erpnext-server<br/>Rust, port 8001]
  rust -- DocType dan fungsi yang sudah diport --> db[(PostgreSQL<br/>database ERPNext)]
  rust -- selain itu diteruskan --> python[ERPNext Python<br/>gunicorn, port 8000]
  python --> db
```

Satu permintaan di Rust (`crates/frappe_http/src/lib.rs`):

1. Ambil koneksi dari pool, muat Custom Field dan Property Setter, cek token API atau cookie sesi.
2. Muat setting situs (zona waktu, pembulatan).
3. Jalankan operasi dalam satu transaksi: `/api/resource/<DocType>` (CRUD) atau `/api/method/<path>` (fungsi).
4. Di pipeline dokumen: cek permission, penamaan, validasi, hook controller, tulis lewat `Store`.
5. Bila database menolak karena konflik tulis, ulangi dari awal.

DocType atau fungsi yang belum diport diteruskan apa adanya ke Python (`--upstream`).

## 3. Konsep dasar

| Istilah | Arti |
|---|---|
| DocType | Definisi satu jenis data (mis. Sales Invoice), berupa file JSON: field, tipe, permission. Satu DocType = satu tabel `tab<Nama>` |
| Dokumen | Satu baris DocType beserta tabel anaknya (mis. baris item faktur) |
| `docstatus` | 0 Draft, 1 Submitted, 2 Cancelled. Yang sudah submit tidak diubah; salah berarti cancel lalu amend |
| Naming series | Pola nomor dokumen, mis. `ACC-SINV-.YYYY.-`, dengan penghitung di `tabSeries` |
| Controller | Logika satu DocType: hook `validate`, `on_submit`, `on_cancel`, dan lainnya |
| Company | Badan usaha; akun, gudang, dan transaksi terikat ke Company |
| GL Entry | Baris jurnal buku besar (debit dan kredit) |
| Stock Ledger Entry | Catatan tiap keluar masuk barang, dengan saldo berjalan dan nilai |
| Bin | Saldo stok terkini per (item, gudang) |
| Payment Ledger Entry | Catatan piutang dan utang per faktur, untuk menghitung sisa tagihan |
| Perpetual inventory | Tiap gerak stok langsung menghasilkan GL Entry |
| Valuasi | Cara menghitung nilai stok keluar: FIFO, LIFO, Moving Average, Standard Cost |

## 4. Alur bisnis utama

Urutan dokumen dan jurnal yang dihasilkan (perpetual inventory):

**Beli**

| Dokumen | Efek |
|---|---|
| Purchase Order | pesanan; belum ada jurnal |
| Purchase Receipt | stok bertambah; Debit Persediaan, Kredit "Stock Received But Not Billed" |
| Purchase Invoice | Debit "Stock Received But Not Billed", Kredit Utang |
| Payment Entry (Pay) | Debit Utang, Kredit Kas |

**Jual**

| Dokumen | Efek |
|---|---|
| Sales Order | pesanan; belum ada jurnal |
| Delivery Note | stok berkurang; Debit HPP, Kredit Persediaan |
| Sales Invoice | Debit Piutang, Kredit Pendapatan |
| Payment Entry (Receive) | Debit Kas, Kredit Piutang |

Kedua alur ini, termasuk pembatalannya, sudah dibandingkan langsung dengan ERPNext Python dan hasilnya sama
(`tools/bench/flow.py`). Pajak, termin, uang muka, retur, dan multi mata uang belum termasuk pembandingan itu.

Dokumen gudang lain: **Stock Entry** (terima, keluar, pindah), **Stock Reconciliation** (opname), **Material Request**.

## 5. Struktur kode

Rust edition 2024 (toolchain `stable`, MSRV 1.85), satu workspace di `crates/`.

```mermaid
flowchart BT
  core[frappe_meta, frappe_core, frappe_http<br/>pengganti Frappe Framework]
  setup[erp_setup<br/>Company, UOM, grup]
  ledger[erp_accounts_core, erp_stock_core<br/>akun, GL, item, gudang, Stock Ledger]
  party[erp_party<br/>Customer, Supplier]
  tx[erp_transactions<br/>pajak, total, harga, retur, status, anggaran]
  docs[erp_accounts, erp_stock, erp_selling, erp_buying<br/>dokumen transaksi]
  server[erpnext_server<br/>binary]
  setup --> core
  ledger --> setup
  party --> ledger
  tx --> party
  docs --> tx
  server --> docs
```

Aturan lapisan: crate tidak boleh saling bergantung melingkar. Ledger dan master di bawah, dokumen di atas. Fungsi
pemetaan `make_X` (mis. order ke faktur) berada di `mappers.rs` crate **dokumen sumber** (`erp_selling`, `erp_buying`,
`erp_stock`, `erp_accounts`). Ia menghasilkan dokumen tujuan sebagai data generik, jadi tidak perlu bergantung pada
crate tujuan.

| Crate | Isi |
|---|---|
| `frappe_meta` | membaca JSON DocType dan membangkitkan struct Rust |
| `frappe_core` | dokumen, permission, penamaan, query, `Store` (memori dan PostgreSQL), scheduler, antrian job, login, lampiran, laporan |
| `frappe_http` | REST API kompatibel Frappe v1 dan proxy ke Python |
| `erpnext_server` | binary; `registry()` menentukan modul mana yang dilayani Rust |

**Dari DocType ke kode.** JSON disalin ke `crates/<crate>/doctypes/` (`tools/sync_doctypes.py`); `build.rs`
membangkitkan struct saat kompilasi; logika Python ditulis sebagai `impl Controller for <Struct>`; `register()` crate itu
mendaftarkan controller dan fungsi. Custom Field tersimpan di `extra` pada struct. Contoh paling kecil:
`crates/erp_quality`.

`Cargo.toml` dan file yang memuat penanda `scaffold` dibangkitkan `tools/gen_docs.py`; ubah lewat skrip itu.

**Database.** Skema milik ERPNext (`bench migrate`): tabel `tab<DocType>`, `tabSingles` (setting), `tabSeries`,
`tabSessions`, `__Auth`. Kode modul tidak menulis SQL ([ADR-001](keputusan/ADR-001-database.md)). Hanya PostgreSQL;
MariaDB (bawaan banyak pengguna ERPNext) belum didukung.

## 6. Yang sudah jalan dan yang belum

Dilayani Rust saat ini (terdaftar di `registry()`): Quality Management, ledger akuntansi dan stok, Accounts, Stock,
Sales Order, Purchase Order, dan mesin transaksi. Modul Setup, Party, Manufacturing, Projects, dan CRM baru metadatanya
yang dimuat, jadi CRUD-nya tetap dilayani Python.

Cakupan per 31 Des, dihitung dari kode (fungsi API dan laporan dicocokkan lewat teks, jadi angkanya perkiraan):

| Bagian | ERPNext | Ada di Rust |
|---|---|---|
| DocType induk (CRUD lewat `controller::<T>`) | 281 | 134: Accounts 73/91, Stock 44/45, Quality 8/8, Selling 6/12, Buying 3/10, lainnya 0 |
| Fungsi API `@frappe.whitelist` tingkat modul | 728 | sekitar 220: Stock 106/148, Accounts 93/190, controllers 18/50, Selling 2/60, lainnya 0 |
| Laporan | 196 | 91 definisi, hampir semuanya Accounts dan Stock |
| Method dokumen (`run_doc_method`, tombol di form) | 170 | 4 nama method; sisanya diteruskan ke Python |
| Baris kode tanpa tes | Python 314 ribu, JS (UI desk) 96 ribu | Rust 141 ribu, ditambah 37 ribu baris tes |

Tabel anak (256 di ERPNext) ikut dilayani bersama induknya. Yang masih dikerjakan Python: UI desk, login dan sesi
saat berjalan berdampingan, pemasangan dan migrasi site (`bench new-site`, `bench migrate`, patch), print format,
email, dan job terjadwal yang belum diport.

Status tugas per modul ([status.json](rencana-kerja/status.json)):

| Modul | Fungsinya | Selesai | Dikerjakan | Belum |
|---|---|---|---|---|
| Accounts | buku besar, faktur, pembayaran, bank, anggaran, laporan keuangan | 60 | 152 | 168 |
| Stock | item, gudang, gerak stok, valuasi, serial dan batch | 23 | 127 | 144 |
| Manufacturing | BOM, Work Order, Job Card, MRP | 5 | 0 | 146 |
| Selling | penawaran, pesanan penjualan | 5 | 7 | 78 |
| Buying | permintaan penawaran, pesanan pembelian | 5 | 4 | 55 |
| Mesin transaksi | pajak, total, harga, retur, status (dipakai semua dokumen) | 17 | 21 | 2 |
| Setup | Company, UOM, grup, wilayah | 9 | 16 | 61 |
| Assets | aset tetap dan penyusutan | 3 | 0 | 51 |
| Projects | proyek, tugas, timesheet | 12 | 7 | 33 |
| CRM | prospek dan peluang | 22 | 15 | 41 |
| Subcontracting | pengerjaan oleh pihak luar | 1 | 0 | 26 |
| Frappe Framework | pengganti framework | 29 | 10 | 7 |
| 11 modul kecil | Support, Maintenance, Quality, Regional, dan lainnya | 39 | 11 | 105 |

Total 1.517 tugas: 230 selesai, 370 dikerjakan, 917 belum. "Selesai" berarti kode dan tesnya ada; itu belum berarti
sudah dibandingkan dengan Python pada data sungguhan.

Contoh yang belum ada: Quotation, Request for Quotation, Supplier Quotation, produksi, aset, print format, email, UI
baru, multi-tenant, MariaDB.

## 7. Menjalankan dan menguji

**Di laptop pemilik jangan menjalankan `cargo build/check/test/clippy`** (antivirus memblokir). Verifikasi lewat CI;
caranya ada di [HANDOVER.md](HANDOVER.md) bagian 6.

Di komputer lain:

```bash
cargo test --workspace --all-features        # tanpa FRAPPE_TEST_PG_URL memakai store memori
cargo build --release -p erpnext-server
# dari folder frappe-bench/sites, dengan ERPNext Python berjalan di 8000:
erpnext-server --site <site> --upstream http://127.0.0.1:8000      # dengar di 127.0.0.1:8001
```

Opsi lain: `--bind`, `--db-pool` (bawaan 16), `--sites-path`, `--scheduler` dan `--bench-dir` (jangan bersamaan dengan
`bench schedule` Python, [ADR-003](keputusan/ADR-003-scheduler-transisi.md)). Pakai hanya pada site uji atau salinan
database.

## 8. Peta dokumen

| Dokumen | Isi |
|---|---|
| [HANDOVER.md](HANDOVER.md) | keadaan sekarang, tugas berikutnya, aturan, verifikasi, jebakan |
| [GRAND-PLAN.md](GRAND-PLAN.md) | tujuan, fase dan gerbangnya, tim, risiko, legal |
| [keputusan/](keputusan/) | ADR: database bersama, pipeline sinkron, scheduler, angka `f64`, UI baru |
| [00-frappe-framework.md](00-frappe-framework.md), [01-mesin-transaksi-bersama.md](01-mesin-transaksi-bersama.md), [modules/](modules/) | analisis ERPNext asli per bagian |
| [rencana-kerja/](rencana-kerja/README.md) | 1.517 tugas dan statusnya |
| [sesi/](sesi/) | catatan sesi: apa yang diport dan bedanya dengan Python |
| [HANDOVER-riwayat.md](HANDOVER-riwayat.md) | arsip sesi lama |

Lisensi kode: GPL-3.0-only, mengikuti ERPNext. Berkas `LICENSE` belum ada. Nama dan logo ERPNext milik Frappe
Technologies, jadi produk yang dijual butuh nama sendiri (GRAND-PLAN bagian 9).
