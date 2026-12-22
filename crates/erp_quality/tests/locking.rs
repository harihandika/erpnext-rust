//! Konkurensi simpan dokumen (FRM-03-006) di PostgreSQL: dua koneksi menyimpan Quality Goal yang sama. Simpan
//! kedua menunggu kunci baris dari simpan pertama, lalu ditolak `TimestampMismatchError`, jadi tidak ada perubahan
//! yang hilang. Butuh `FRAPPE_TEST_PG_URL`; tanpa itu tes dilewati.

mod common;

use std::cell::Cell;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use common::{ctx, registry, seed};
use erp_quality::*;
use frappe_core::document;
use frappe_core::{Ctx, Error, PgStore, Registry, Result};

const GOAL: &str = "Reduce Returns";

fn no_sleep(_: Duration) {}

/// Store di schema sementara berisi satu Quality Goal, plus koneksi kedua ke schema yang sama.
fn stores(url: &str, reg: &Registry) -> Result<(PgStore, PgStore)> {
    let mut a = PgStore::temp_schema(url, reg)?;
    seed(reg, &mut a)?;
    {
        let mut c = ctx(&mut a, reg);
        let mut g: QualityGoal = document::new_doc(&c)?;
        g.goal = Some(GOAL.into());
        document::insert(&mut c, &mut g)?;
    }
    let schema = a.schema().unwrap_or_default().replace('"', "\"\"");
    let mut b = PgStore::connect(url)?;
    b.execute(&format!("set search_path to \"{schema}\""))?;
    Ok((a, b))
}

/// Koneksi A menyimpan dan menahan transaksinya `hold`; koneksi B menyimpan versi lama yang sama setelah A
/// mengunci baris. Mengembalikan hasil B, jumlah percobaan B, dan lama B menunggu.
fn race(
    reg: &Registry,
    a: &mut PgStore,
    b: &mut PgStore,
    hold: Duration,
) -> Result<(Result<()>, u32, Duration)> {
    let mut ca = ctx(a, reg);
    let stale: QualityGoal = document::get(&mut ca, GOAL)?;
    let (locked, wait) = mpsc::channel();
    std::thread::scope(|scope| -> Result<(Result<()>, u32, Duration)> {
        let worker = scope.spawn(move || {
            let mut cb = Ctx::new(b, reg, "Administrator");
            cb.sleep = no_sleep;
            let attempts = Cell::new(0);
            if wait.recv().is_err() {
                return (Err(Error::validation("A gagal")), 0, Duration::ZERO);
            }
            let start = Instant::now();
            let out = cb.transaction_with_retry(|cb| {
                attempts.set(attempts.get() + 1);
                let mut g = stale.clone();
                g.frequency = Some("Weekly".into());
                document::save(cb, &mut g)
            });
            (out, attempts.get(), start.elapsed())
        });
        // `move`: pengirim ikut dibuang saat transaksi A selesai, jadi B tidak menunggu selamanya bila A gagal.
        let saved = ca.transaction(move |ca| {
            let mut g: QualityGoal = document::get(ca, GOAL)?;
            g.frequency = Some("Daily".into());
            document::save(ca, &mut g)?;
            // Bila kirim gagal, B sudah berhenti; join di bawah melaporkannya.
            let _ = locked.send(());
            std::thread::sleep(hold);
            Ok(())
        });
        let joined = worker.join().map_err(|_| Error::validation("thread B panik"));
        saved?;
        joined
    })
}

#[test]
fn second_save_waits_then_gets_timestamp_mismatch() -> Result<()> {
    let Ok(url) = std::env::var(frappe_core::store::TEST_PG_URL) else {
        return Ok(());
    };
    let reg = registry()?;
    let hold = Duration::from_millis(600);

    // READ COMMITTED: setelah A commit, B membaca `modified` baru lalu ditolak.
    let (mut a, mut b) = stores(&url, &reg)?;
    let (out, attempts, waited) = race(&reg, &mut a, &mut b, hold)?;
    assert!(matches!(out, Err(Error::Conflict { .. })), "{out:?}");
    assert_eq!(attempts, 1);
    assert!(waited >= hold / 2, "B menunggu kunci baris A: {waited:?}");

    // REPEATABLE READ (isolasi Frappe di PostgreSQL): `for update` B gagal serialisasi (`40001`), transaksi
    // diulang, lalu percobaan kedua ditolak `TimestampMismatchError`.
    let (mut a, mut b) = stores(&url, &reg)?;
    b.execute("set session characteristics as transaction isolation level repeatable read")?;
    let (out, attempts, _) = race(&reg, &mut a, &mut b, hold)?;
    assert!(matches!(out, Err(Error::Conflict { .. })), "{out:?}");
    assert_eq!(attempts, 2, "serialization failure diulang sekali");

    let mut c = ctx(&mut a, &reg);
    let saved: QualityGoal = document::get(&mut c, GOAL)?;
    assert_eq!(saved.frequency.as_deref(), Some("Daily"), "simpan A yang menang");
    Ok(())
}
