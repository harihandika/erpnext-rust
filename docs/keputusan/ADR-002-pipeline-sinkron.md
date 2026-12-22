# ADR-002: Pipeline dokumen sinkron

**Status:** Diterima (22 Des 2026)  
**Tugas terkait:** FRM-03-001, FRM-04-002, FRM-06-001

## Keputusan

1. Trait `Store` dan pipeline dokumen (`frappe_core::document`) **sinkron**, tanpa `async`. Hook controller juga sinkron.
2. Server HTTP (async, misalnya axum atau tokio) memanggil pipeline lewat `tokio::task::spawn_blocking`, satu transaksi per permintaan, seperti satu request Frappe yang memegang satu koneksi DB.
3. Store SQL untuk FRM-03-001 memakai driver sinkron (crate `mysql`, `postgres`) dengan pool koneksi (`r2d2`), bukan sqlx async.

## Alasan

- Hook ERPNext saling memanggil secara bersarang (`get_doc`, `save` dokumen lain di dalam `validate`). Versi async butuh `async fn` di trait dan `Box::pin` di setiap rekursi. Kodenya lebih panjang dan error borrow lebih sulit dibaca.
- Satu dokumen diproses berurutan di satu transaksi. Async tidak mempercepat jalur ini, karena konkurensi datang dari banyak request, bukan dari dalam satu request.
- Kode modul jadi sama dengan logika Python dan mudah dibaca saat port.

## Konsekuensi

- (+) Controller modul ditulis sebagai fungsi biasa. `MemoryStore` dan store SQL bisa saling ganti tanpa mengubah modul.
- (-) Jumlah thread blocking menjadi batas konkurensi. Atur ukuran pool tokio sama dengan pool koneksi DB.
- (-) Tugas FRM-03-001 di rencana menyebut sqlx. Teks tugas tidak diubah, tetapi implementasinya mengikuti ADR ini.
