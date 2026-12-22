# ADR-001: Database bersama dengan ERPNext dulu, skema baru menyusul

**Status:** Diterima (21 Des 2026)  
**Tugas terkait:** FRM-01-003, FRM-03-001, FRM-03-002, FRM-11-003

## Keputusan

1. **Tahap 1, database bersama.** Rust memakai database yang sama dengan ERPNext (MariaDB atau PostgreSQL, tabel `tab<DocType>`, kolom standar Frappe). Modul dipindah satu per satu ke Rust, sementara ERPNext Python tetap menjalankan modul yang belum dipindah.
2. **Tahap 2, skema baru.** Setelah semua modul berjalan di Rust dan ERPNext Python dimatikan, skema bisa diganti (primary key angka/UUID, foreign key, tipe kolom tepat) lewat migrasi data.

## Aturan agar tahap 2 tetap murah

- Kode modul **tidak boleh menulis SQL ke tabel `tab*` secara langsung**. Semua akses data lewat lapisan repository di `frappe_core` (FRM-03-001, FRM-03-003).
- Pemetaan DocType ke tabel dan kolom ada di satu tempat (dari metadata `frappe_meta`), sehingga saat skema berubah cukup lapisan itu yang diganti.
- Logika bisnis bekerja dengan struct hasil codegen, bukan baris database mentah.
- Selama tahap 1, skema tidak boleh diubah dengan cara yang membuat ERPNext Python rusak (tidak menghapus atau mengganti nama kolom).

## Konsekuensi

- (+) Sistem bisa dipakai sejak modul pertama selesai, dan data tetap satu.
- (+) Hasil Rust bisa langsung dibandingkan dengan Python pada data yang sama (differential test).
- (-) Selama tahap 1, desain tabel mengikuti ERPNext apa adanya.
- (-) Tahap 2 tetap butuh skrip migrasi data dan uji ulang.

## Yang masih terbuka

- Frontend: meniru API Frappe agar UI lama tetap jalan, atau membuat UI baru. Dengan database bersama, UI lama tetap bisa dipakai untuk modul yang belum dipindah.
