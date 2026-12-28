# Petunjuk untuk agen AI

Proyek: menulis ulang ERPNext ke Rust. Pemilik berbahasa Indonesia; jawab dalam bahasa Indonesia.

Sebelum mengerjakan apa pun, baca berurutan:

1. [docs/APLIKASI.md](docs/APLIKASI.md): aplikasi ini apa, konsep, alur bisnis, arsitektur, struktur kode.
2. [docs/HANDOVER.md](docs/HANDOVER.md): keadaan sekarang, tugas berikutnya, aturan, cara verifikasi, jebakan.
3. [docs/GRAND-PLAN.md](docs/GRAND-PLAN.md): tujuan, fase, dan gerbang.

Cek juga keadaan sebenarnya dengan `git status` dan `git log`; dokumen bisa tertinggal.

Aturan yang paling penting (lengkapnya di HANDOVER bagian 5):

- Minta izin pemilik sebelum merge atau push ke `main`, menghapus branch, atau deploy. Jangan force-push.
- Jangan menjalankan `cargo build/check/test/clippy` di laptop pemilik (antivirus memblokir). `cargo fmt` boleh.
  Verifikasi lewat CI GitHub.
- Angka (GL, stok, pajak, total) harus sama dengan ERPNext Python.
- Repo publik: jangan commit kredensial.
- Akhiri sesi dengan memperbarui `docs/HANDOVER.md`.
