# Sesi sle-bacaan-terbatas: posting stok tidak lagi membaca seluruh riwayat

Branch: `sle-bacaan-terbatas`, dari `36cf797`. File yang diubah: `erp_stock_core/src/ledger.rs`; di `erp_stock/src/`
`endpoints.rs`, `stock_entry.rs`, dan `stock_reconciliation.rs`; tes `erp_stock_core/tests/ledger.rs`;
`tools/bench/load.py` dan `.github/workflows/bench.yml`.

## Status CI

- CI run 52233135744 (`e92e99f`) **sengaja gagal**: tes `fallback_rate_ignores_later_entries` ditulis dulu untuk
  membuktikan beda dengan Python (hasil lama `-1000`, seharusnya `-250`).
- CI run 52239112155 (`c38136c`) hijau (memori dan PostgreSQL).
- Bench run 52233149214 (`e92e99f`, kode ledger lama): kondisi awal uji beban.
- Bench run 52239255044 (`c38136c`): smoke dan alur beli-jual 155 ok, 0 GAGAL, 1 catatan (`old_parent`); 30 cek
  integritas stok ok.

## Yang dikerjakan

- `entries()` (baca dan kunci seluruh riwayat (item, gudang)) dihapus. Gantinya query berbatas:
  - `balance_at`: satu entri terakhir pada atau sebelum waktu `at`;
  - `recompute`: satu entri sebelum `from`, lalu entri sejak `from`;
  - `fallback_rate`: satu entri, lewat `last_rate`.
- `fallback_rate` menerima `before: Option<&Before>` dan membatasi waktu seperti `get_prior_ledger_condition`.
  Pemanggil: `recompute` (waktu dan `creation` entri), Stock Entry, `get_incoming_rate` (hanya bila ada
  `posting_date`), dan Stock Reconciliation.
- Urutan ledger tetap `posting_datetime`, `creation`, lalu `name`.
- `load.py`: skenario `stock-history` (item dengan 10.000 entri yang disisipkan lewat SQL), kolom p50 submit, dan
  perbandingan dengan item baru. `bench.yml` menjalankannya pada 1 pengguna bila `-f load=true`.

## Hasil ukur

p50 submit dengan 1 pengguna, Rust:

| Item | Sebelum | Sesudah |
|---|---|---|
| baru | 34,2 ms | 27,5 ms |
| riwayat 10.000 entri | 409,9 ms | 27,5 ms |

Stok berebut satu item, Rust (dalam kurung: kelipatan Python):

| Pengguna | Siklus/s sebelum | Siklus/s sesudah | p95 submit sebelum | p95 submit sesudah |
|---|---|---|---|---|
| 4 | 12,5 (1,79x) | 19,4 (2,87x) | 507 ms | 598 ms |
| 16 | 6,6 (0,92x) | 17,7 (2,47x) | 3.930 ms | 2.021 ms |

Variasi antar-run runner cukup besar: `journal` 4 pengguna, yang kodenya tidak diubah, turun dari 77,4 ke 57,9
siklus/s. Tiap kondisi baru diukur satu run.

## Konkurensi

Yang dikunci sekarang hanya entri sebelum `from` dan sesudahnya. Keamanannya bergantung pada tulisan baris Bin:
`recompute` selalu menulis Bin, jadi dua transaksi pada (item, gudang) yang sama berkonflik dan yang kalah diulang.
Cek integritas uji beban lulus pada 4 dan 16 pengguna. Posting **mundur** yang serentak belum diuji.

## Belum

- Item serial/batch: saldo per batch di `recompute` masih membaca semua entri lama yang punya bundle, satu bundle per
  entri. `check_future_entries` (`bundle.rs`) juga masih membaca seluruh entri item.
- Python tidak memanggil `get_valuation_rate` di Stock Reconciliation; rate cadangan di Rust (kini dibatasi waktu
  posting) belum dibandingkan dengan Python.
- Dibaca dari kode, belum dites: tanpa `posting_date`, `get_incoming_rate` Python mencari saldo sebelum 1900 (tidak
  ada), sedangkan Rust memakai saldo sekarang.

## Saran status

Tidak ada tugas yang naik status.
