# ADR-005: Frontend diganti UI baru

**Status:** Diterima (keputusan pemilik)
**Tugas terkait:** FRM-01-003

## Konteks

[ADR-001](ADR-001-database.md) menyisakan satu pertanyaan: Rust meniru API Frappe agar desk lama tetap jalan, atau
UI dibuat baru.

## Keputusan

Desk Frappe diganti UI baru.

## Akibat

- API Rust tidak wajib meniru semua endpoint yang hanya dipakai desk. Bentuk API untuk UI baru dirancang tersendiri.
- Kode JavaScript form ERPNext tidak dijalankan di UI baru. Perilaku yang ada di sana (isian otomatis, tombol,
  filter pilihan) harus ditulis ulang, di UI atau di server.
- Selama transisi, desk Frappe tetap dipakai untuk bagian yang belum punya UI baru (asumsi, mengikuti ADR-001).
  Selama itu kompatibilitas `/api/resource` dan `/api/method` yang sudah ada dipertahankan.
- `make_mapped_doc` dan `map_docs` hanya perlu diport bila desk harus memakai mapper Rust selama transisi.

## Yang masih terbuka

- Teknologi UI (mis. React, Vue, Svelte, atau Rust/WASM) dan bentuk API-nya.
- Kapan UI mulai dikerjakan, dan modul mana yang pertama.
