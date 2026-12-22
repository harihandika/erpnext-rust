# 00. Framework Frappe: yang harus ikut ditulis ulang

ERPNext bukan aplikasi yang berdiri sendiri. Ia adalah *app* di atas **Frappe Framework**, dan sebagian besar "perilaku aplikasi" sebenarnya datang dari Frappe, bukan dari kode ERPNext. Rewrite ke Rust berarti `frappe_core` harus menyediakan pengganti untuk semua bagian di bawah ini yang dipakai ERPNext.

Kode Frappe tidak ada di komputer ini, jadi ukurannya belum dihitung. Daftar di bawah berasal dari cara ERPNext memakainya.

## 1. Metadata DocType (inti segalanya)

- Setiap DocType didefinisikan dalam file JSON (`<modul>/doctype/<nama>/<nama>.json`): field, tipe, opsi, wajib/tidak, `fetch_from`, `depends_on`, permission per role.
- ERPNext punya **537 DocType**: 256 child table, 84 submittable, plus single (settings) dan tree.
- Frappe membuat tabel `tab<Nama DocType>` dari JSON ini dan menyinkronkan skema saat `bench migrate`.
- Kolom standar di setiap tabel: `name` (primary key string), `owner`, `creation`, `modified`, `modified_by`, `docstatus`, `idx`. Child table menambah `parent`, `parentfield`, `parenttype`.
- **Custom Field** dan **Property Setter** memungkinkan pengguna mengubah DocType saat runtime tanpa kode. Accounting Dimension di ERPNext memakainya untuk menambah kolom ke puluhan DocType.

**Keputusan untuk Rust:** generate struct Rust dari JSON DocType (codegen saat build) untuk field standar, ditambah satu wadah untuk field kustom (mis. kolom JSON atau tabel terpisah). Metadata JSON tetap disimpan agar UI dan validasi generik bisa memakainya.

## 2. Siklus hidup dokumen

- `docstatus`: 0 = Draft, 1 = Submitted, 2 = Cancelled. Dokumen yang sudah di-submit tidak boleh diubah, kecuali field bertanda `allow_on_submit`.
- *Amend*: dokumen yang dibatalkan disalin menjadi `NAMA-1` dengan `amended_from`.
- Hook controller yang dipanggil berurutan: `autoname`, `before_insert`, `validate`, `before_save`, `on_update`, `before_submit`, `on_submit`, `before_cancel`, `on_cancel`, `on_trash`, `on_update_after_submit`.
- `hooks.py` ERPNext juga mendaftarkan **30 handler `doc_events`** yang menempel ke DocType milik Frappe atau modul lain.

**Keputusan untuk Rust:** satu trait `DocController` dengan method default kosong untuk setiap hook, dan pipeline `save()` / `submit()` / `cancel()` di `frappe_core` yang menjalankannya di dalam satu transaksi database.

## 3. Penamaan (naming series)

- Pola seperti `SINV-.YYYY.-.#####` dengan counter di tabel `tabSeries`, plus `autoname` berbasis field, hash, atau prompt.
- `naming_series_variables` di hooks menambah variabel kustom.
- Counter harus aman terhadap konkurensi (row lock).

## 4. Permission

- Role permission per DocType (read, write, create, submit, cancel, amend, report, export, print, email, share).
- **User Permission**: membatasi pengguna ke record tertentu (mis. hanya Company A).
- Hook `permission_query_conditions` dan `has_permission` di ERPNext menambah filter SQL dan pengecekan kustom.
- Share per dokumen, dan permission level per field (`permlevel`).

## 5. API

- `/api/resource/<DocType>` (CRUD generik) dan `/api/method/<path>` untuk fungsi bertanda `@frappe.whitelist`.
- ERPNext punya **837 endpoint whitelist**. UI desk memanggilnya langsung, jadi UI lama hanya bisa dipakai bila API Rust kompatibel.
- Link field memakai query pencarian (`controllers/queries.py`, 1.302 baris).

## 6. Job latar belakang, scheduler, dan realtime

- Antrian RQ + Redis untuk `frappe.enqueue` (reposting stok, BOM update, bulk transaction, impor data).
- **45 job terjadwal** di `hooks.py` (setiap 15 menit, harian 00:45, hourly, daily, weekly, monthly, versi `_long`, dan `daily_maintenance`).
- Socket.IO untuk notifikasi realtime dan progress bar.

**Keputusan untuk Rust:** tokio + antrian job yang persisten (tabel database atau Redis), dan scheduler cron.

## 7. Laporan, cetak, dan dokumen

- 196 laporan di ERPNext: Script Report (Python + JS filter), Query Report (SQL), dan Report Builder.
- Print Format berbasis Jinja, dirender ke HTML lalu PDF.
- Letter Head, Print Heading, Email Template.

## 8. Fitur kolaborasi dan utilitas

- Version (riwayat perubahan per field), Comment, Assignment (ToDo), Activity log, Tag, Like.
- Email masuk/keluar, Notification, Auto Repeat (dokumen berulang).
- Data Import/Export, File attachment, Rename dokumen (memperbarui semua Link yang merujuk).
- Terjemahan, format angka, tanggal, dan mata uang per pengguna.
- Multi-tenant: satu site = satu database.

## 9. DocType Frappe yang paling sering dirujuk ERPNext

| DocType Frappe | Jumlah field Link/Table dari ERPNext |
|---|---|
| Currency | 61 |
| DocType (untuk Dynamic Link) | 60 |
| User | 32 |
| Address | 26 |
| Contact | 26 |
| Letter Head | 23 |
| Print Heading | 17 |
| Auto Repeat | 12 |
| UTM Campaign | 10 |
| Language | 10 |
| Country | 10 |
| Role | 9 |

Semua ini harus tersedia di `frappe_core` sebelum modul ERP pertama bisa berjalan.

## 10. UI (frontend)

- Desk UI Frappe (form, list, report, tree view) dibangkitkan dari metadata DocType, ditambah JS per DocType.
- JS/TS/Vue di modul ERPNext sekitar 71 ribu baris, ditambah sekitar 22 ribu baris di `erpnext/public`.
- `banking/` adalah aplikasi React (Vite) terpisah untuk rekonsiliasi bank, dan `islands/` berisi komponen frontend tambahan.

Pilihannya:

1. **API kompatibel Frappe**: Rust meniru `/api/resource`, `/api/method`, dan endpoint `frappe.desk.*` sehingga desk UI lama tetap jalan. Ini paling hemat UI, tapi kontrak API yang harus ditiru sangat besar.
2. **Frontend baru** (mis. React/Svelte, atau Leptos di Rust) yang dibangkitkan dari metadata yang sama. Ini lebih bersih, tapi seluruh UI ditulis ulang.

Keputusan ini sebaiknya diambil sebelum fase 1, karena ia menentukan bentuk API `frappe_core`.
