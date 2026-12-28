# ERPNext -> Rust: peta modul dan rencana rewrite

Penulisan ulang backend ERPNext ke Rust. Server `erpnext-server` memakai database PostgreSQL yang sama dengan ERPNext dan meneruskan bagian yang belum diport ke Python.

**Mulai di sini:**

- [docs/APLIKASI.md](docs/APLIKASI.md): aplikasi ini apa, konsep, arsitektur, dan struktur kode.
- [docs/HANDOVER.md](docs/HANDOVER.md): keadaan sekarang, tugas berikutnya, aturan, dan cara verifikasi.
- [docs/GRAND-PLAN.md](docs/GRAND-PLAN.md): tujuan, fase, dan gerbang.

Sisa halaman ini berisi analisis awal ERPNext dan peta modul.

- **Sumber yang dianalisis:** `..\erpnext` (salinan `frappe/erpnext` branch `develop`, commit `d3b730007`, 21 Des 2026, versi `17.0.0-dev`).
- **Data mentah:** [`data/erpnext_survey.json`](data/erpnext_survey.json) berisi semua DocType, field Link, laporan, ukuran kode, dan import per modul. Dokumen di `docs/modules` dibangkitkan dari data ini.

## Ukuran ERPNext

| Metrik | Nilai |
|---|---|
| Modul | 21 |
| DocType | 537 (256 child table, 84 submittable) |
| Laporan | 196 |
| Python non-tes | sekitar 293 ribu baris (termasuk `controllers`) |
| Python tes | sekitar 307 ribu baris |
| JS/TS/Vue di modul | sekitar 71 ribu baris (ditambah sekitar 22 ribu di `erpnext/public`) |
| Endpoint API whitelist | 837 |
| Job terjadwal | 45 |

Angka ini belum termasuk **Frappe Framework**, yang juga harus diganti. Lihat [docs/00-frappe-framework.md](docs/00-frappe-framework.md).

## Dokumen

- [00. Framework Frappe yang harus ikut ditulis ulang](docs/00-frappe-framework.md)
- [01. Mesin transaksi bersama (`erpnext/controllers`)](docs/01-mesin-transaksi-bersama.md)
- [Rencana kerja: 1.517 tugas per fase, modul, dan paket kerja](docs/rencana-kerja/README.md), juga tersedia sebagai [CSV](docs/rencana-kerja/tasks.csv)
- Modul:

| No | Modul | DocType | Transaksi | Laporan | Python | Tes Python | Kompleksitas | Crate |
|---|---|---|---|---|---|---|---|---|
| 01 | [Setup](docs/modules/01-setup.md) | 40 | 1 | 0 | 9.987 | 7.314 | Sedang | `erp_setup` |
| 02 | [Accounts](docs/modules/02-accounts.md) | 190 | 31 | 57 | 88.409 | 82.536 | Sangat tinggi | `erp_accounts_core` + `erp_accounts` |
| 03 | [Stock](docs/modules/03-stock.md) | 78 | 17 | 54 | 77.339 | 90.883 | Sangat tinggi | `erp_stock_core` + `erp_stock` |
| 04 | [Selling](docs/modules/04-selling.md) | 20 | 5 | 23 | 13.765 | 15.357 | Tinggi | `erp_selling` |
| 05 | [Buying](docs/modules/05-buying.md) | 19 | 4 | 10 | 7.929 | 7.960 | Sedang-tinggi | `erp_buying` |
| 06 | [Manufacturing](docs/modules/06-manufacturing.md) | 53 | 8 | 21 | 35.038 | 44.924 | Tinggi | `erp_manufacturing` |
| 07 | [Projects](docs/modules/07-projects.md) | 15 | 2 | 5 | 6.423 | 5.849 | Sedang | `erp_projects` |
| 08 | [CRM](docs/modules/08-crm.md) | 28 | 2 | 9 | 5.838 | 4.619 | Rendah-sedang | `erp_crm` |
| 09 | [Assets](docs/modules/09-assets.md) | 26 | 8 | 3 | 8.931 | 9.242 | Sedang-tinggi | `erp_assets` |
| 10 | [Subcontracting](docs/modules/10-subcontracting.md) | 13 | 3 | 3 | 4.796 | 13.614 | Tinggi | `erp_subcontracting` |
| 11 | [Support](docs/modules/11-support.md) | 11 | 0 | 4 | 3.006 | 3.148 | Rendah-sedang | `erp_support` |
| 12 | [Maintenance](docs/modules/12-maintenance.md) | 5 | 2 | 1 | 1.181 | 904 | Rendah | `erp_maintenance` |
| 13 | [Quality Management](docs/modules/13-quality-management.md) | 16 | 0 | 1 | 777 | 509 | Rendah | `erp_quality` |
| 14 | [Regional](docs/modules/14-regional.md) | 5 | 0 | 4 | 3.648 | 1.831 | Rendah-sedang | `erp_regional` |
| 15 | [ERPNext Integrations](docs/modules/15-erpnext-integrations.md) | 1 | 0 | 0 | 530 | 241 | Rendah | `erp_integrations` |
| 16 | [Telephony](docs/modules/16-telephony.md) | 5 | 1 | 0 | 528 | 571 | Rendah | `erp_telephony` |
| 17 | [Communication](docs/modules/17-communication.md) | 2 | 0 | 0 | 69 | 76 | Rendah | `erp_communication` |
| 18 | [Bulk Transaction](docs/modules/18-bulk-transaction.md) | 2 | 0 | 0 | 172 | 252 | Rendah | `erp_bulk_transaction` |
| 19 | [EDI](docs/modules/19-edi.md) | 2 | 0 | 0 | 586 | 403 | Rendah | `erp_edi` |
| 20 | [Portal](docs/modules/20-portal.md) | 2 | 0 | 0 | 134 | 29 | Rendah | `erp_portal` |
| 21 | [Utilities](docs/modules/21-utilities.md) | 4 | 0 | 1 | 2.417 | 1.141 | Rendah | `erp_utilities` |

"Python" dan "Tes Python" dalam baris. Kolom "Transaksi" adalah jumlah DocType submittable.

## Masalah utama: modul ERPNext saling bergantung melingkar

Di Python, modul bebas saling import. Contohnya Accounts mengimpor Stock (53 baris import) dan Stock mengimpor Accounts (79), Stock mengimpor Manufacturing (29) dan Manufacturing mengimpor Stock (65). Crate Rust tidak boleh melingkar, jadi rencana crate di sini memecah modul besar menjadi lapisan:

```mermaid
flowchart BT
  core[frappe_core<br/>metadata, DB, siklus dokumen, permission, API, job]
  setup[erp_setup<br/>Company, UOM, grup, Territory]
  acore[erp_accounts_core<br/>Account, Cost Center, GL Entry, Payment Ledger]
  score[erp_stock_core<br/>Item, Warehouse, SLE, Bin, valuasi]
  party[erp_party<br/>Customer, Supplier, default pihak]
  tx[erp_transactions<br/>pajak dan total, pricing, retur, status updater]
  docs[erp_selling / erp_buying / erp_stock / erp_accounts<br/>dokumen transaksi]
  upper[erp_manufacturing / erp_assets / erp_projects]
  top[erp_subcontracting]
  side[erp_crm / erp_support / erp_quality / erp_maintenance / lainnya]

  setup --> core
  acore --> setup
  score --> acore
  party --> score
  tx --> party
  docs --> tx
  upper --> docs
  top --> upper
  side --> setup
```

Tiga aturan agar arah dependensi tetap satu arah:

1. **Ledger dan master di lapisan bawah, dokumen di atas.** GL Entry dan Stock Ledger Entry ada di crate `*_core`, dan Customer serta Supplier ada di `erp_party`. Sales Invoice, Delivery Note, dan dokumen lain ada di crate di atasnya.
2. **Fungsi pemetaan `make_X` pindah ke crate tujuan.** Misalnya `make_delivery_note` dari Sales Order ditaruh di `erp_stock`, bukan di `erp_selling`. Pemetaan membaca dokumen sumber sebagai dokumen generik berbasis metadata, seperti `get_mapped_doc` di Python, sehingga crate tujuan tidak perlu bergantung pada crate sumber. Ini penting karena ada pemetaan dua arah, misalnya Sales Invoice ke Delivery Note dan sebaliknya. *Pelaksanaannya berbeda:* mapper berada di crate dokumen sumber dan menghasilkan dokumen tujuan sebagai data generik (lihat [docs/APLIKASI.md](docs/APLIKASI.md)).
3. **Pembaruan balik lewat konfigurasi atau event, bukan panggilan langsung.** Contohnya Sales Invoice memperbarui `per_billed` di Sales Order lewat `status_updater` berbasis data, dan purpose Stock Entry milik Manufacturing lewat trait yang diimplementasikan `erp_manufacturing`.

Field Link cukup disimpan sebagai string ID, jadi merujuk DocType di crate lain tidak memerlukan dependensi crate. Dependensi hanya diperlukan bila kode memanggil logika crate lain. Dependensi tiap crate tercatat di `crates/*/Cargo.toml`, dan sudah dicek tidak ada siklus.

## Urutan rewrite yang disarankan

| Fase | Isi | Tujuan |
|---|---|---|
| 0 | `frappe_core` minimal + `erp_quality` | Membuktikan metadata, CRUD, tree, permission, dan API pada modul tanpa ketergantungan ERP |
| 1 | `erp_setup`, `erp_accounts_core`, `erp_stock_core` | Company, bagan akun, posting GL, Item, gudang, posting stok dan valuasi |
| 2 | `erp_party`, `erp_transactions`, `erp_crm` | Customer dan Supplier, `taxes_and_totals`, Pricing Rule, `get_item_details`, retur, status updater, Lead dan Opportunity (dibutuhkan Selling) |
| 3 | `erp_selling`, `erp_buying`, `erp_stock`, `erp_accounts` | Alur order-to-cash dan procure-to-pay berjalan ujung ke ujung |
| 4 | `erp_manufacturing`, `erp_assets`, `erp_projects`, lalu `erp_subcontracting` | Produksi, aset tetap, proyek |
| 5 | `erp_support`, `erp_maintenance`, `erp_regional` (termasuk Indonesia), sisanya | Modul pinggiran |

Rincian tugas untuk setiap fase dan modul ada di [docs/rencana-kerja](docs/rencana-kerja/README.md).

## Keputusan yang perlu diambil sebelum mulai

1. **Strategi migrasi.** *Sudah diputuskan:* database bersama dulu, skema baru menyusul ([ADR-001](docs/keputusan/ADR-001-database.md)). Latar belakangnya: *strangler*, Rust memakai skema database yang sama (`tab<DocType>`, MariaDB atau PostgreSQL) dan mengambil alih modul satu per satu, sementara ERPNext Python tetap menjalankan sisanya. Alternatifnya, rewrite total dengan skema baru, lebih bersih tapi tidak bisa dipakai sebelum semuanya selesai.
2. **Metadata runtime vs codegen.** *Sudah dijalankan:* codegen struct Rust dari JSON DocType, ditambah wadah field kustom (`extra`). Pipeline dokumen sinkron ([ADR-002](docs/keputusan/ADR-002-pipeline-sinkron.md)).
3. **Frontend.** *Sudah diputuskan:* desk Frappe diganti UI baru ([ADR-005](docs/keputusan/ADR-005-frontend.md)); teknologinya belum dipilih.
4. **Cakupan.** Tidak semua 21 modul mungkin Anda butuhkan. Memilih modul yang dipakai bisa memangkas pekerjaan secara besar.
5. **Job terjadwal selama transisi.** *Sudah diputuskan:* Rust menjadi satu-satunya scheduler dan meneruskan job yang belum diport ke Python ([ADR-003](docs/keputusan/ADR-003-scheduler-transisi.md)).

## Tes Python sebagai spesifikasi

ERPNext punya sekitar 307 ribu baris tes, lebih banyak dari kode aplikasinya. Gunakan sebagai spesifikasi:

- Port skenario tes ke Rust per modul.
- Jalankan *differential testing*: input yang sama ke ERPNext Python dan Rust, lalu bandingkan GL Entry, Stock Ledger Entry, dan total dokumen.

## Kerangka Cargo

Workspace Cargo berisi 29 crate di `crates/` (Rust edition 2024, lisensi GPL-3.0 mengikuti ERPNext). Isi tiap crate dan aturan
lapisannya dijelaskan di [docs/APLIKASI.md](docs/APLIKASI.md). Verifikasi lewat CI GitHub Actions
(`.github/workflows/ci.yml`: fmt, clippy `-D warnings`, tes memori dan PostgreSQL) dan bench ERPNext
(`.github/workflows/bench.yml`).

Di komputer pemilik jangan menjalankan `cargo build`, `clippy`, atau `test`: antivirus memblokirnya. `cargo fmt` aman.
Di komputer lain:

```powershell
cargo fmt --all
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
```
