//! Locking baris dan retry (FRM-03-006): `Ctx::transaction_with_retry` seperti `execute_job`, `for update`
//! `nowait`/`skip locked`, dan deteksi deadlock PostgreSQL. Tes PostgreSQL butuh fitur `postgres` dan
//! `FRAPPE_TEST_PG_URL`; tanpa itu dilewati.

use std::cell::{Cell, RefCell};
use std::time::Duration;

use frappe_core::{Ctx, Error, MemoryStore, Registry, Result, TRANSACTION_RETRIES};

thread_local! {
    static SLEPT: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
}

fn record_sleep(d: Duration) {
    SLEPT.with(|s| s.borrow_mut().push(d.as_secs()));
}

fn slept() -> Vec<u64> {
    SLEPT.with(|s| s.borrow_mut().drain(..).collect())
}

#[test]
fn retry_repeats_only_retryable_errors() -> Result<()> {
    let reg = Registry::default();
    let mut store = MemoryStore::default();
    let mut ctx = Ctx::new(&mut store, &reg, "Administrator");
    ctx.sleep = record_sleep;
    let calls = Cell::new(0);

    let out = ctx.transaction_with_retry(|_| {
        calls.set(calls.get() + 1);
        if calls.get() < 3 {
            Err(Error::Deadlock("deadlock detected".into()))
        } else {
            Ok(calls.get())
        }
    });
    assert_eq!(out?, 3);
    assert_eq!(slept(), [1, 2], "tunggu retry + 1 detik");

    calls.set(0);
    let out: Result<()> = ctx.transaction_with_retry(|_| {
        calls.set(calls.get() + 1);
        Err(Error::LockTimeout("lock not available".into()))
    });
    assert!(matches!(out, Err(Error::LockTimeout(_))));
    assert_eq!(
        calls.get(),
        TRANSACTION_RETRIES + 1,
        "percobaan pertama + 5 ulang"
    );
    assert_eq!(slept(), [1, 2, 3, 4, 5]);

    calls.set(0);
    let out: Result<()> = ctx.transaction_with_retry(|_| {
        calls.set(calls.get() + 1);
        Err(Error::validation("bukan masalah konkurensi"))
    });
    assert!(matches!(out, Err(Error::Validation { .. })));
    assert_eq!(calls.get(), 1);

    calls.set(0);
    let out: Result<()> = ctx.transaction(|ctx| {
        ctx.transaction_with_retry(|_| {
            calls.set(calls.get() + 1);
            Err(Error::Deadlock("deadlock detected".into()))
        })
    });
    assert!(matches!(out, Err(Error::Deadlock(_))));
    assert_eq!(calls.get(), 1, "transaksi bertingkat tidak diulang");
    assert!(slept().is_empty());

    assert_eq!(Error::Deadlock(String::new()).kind(), "QueryDeadlockError");
    assert_eq!(Error::LockTimeout(String::new()).kind(), "QueryTimeoutError");
    Ok(())
}

#[cfg(feature = "postgres")]
mod pg {
    use frappe_core::meta::serde_json::{Value, json};
    use frappe_core::query::{Filter, RowLock, StoreQuery, condition, order};
    use frappe_core::store::TEST_PG_URL;
    use frappe_core::{Error, PgStore, Registry, Result, Row, Store};

    const ROLE: &str = "Role";

    fn role(name: &str) -> Row {
        let row = json!({"name": name, "role_name": name, "creation": "2026-12-22 08:00:00",
            "modified": "2026-12-22 08:00:00", "owner": "Administrator", "modified_by": "Administrator",
            "docstatus": 0, "idx": 0});
        row.as_object().cloned().unwrap_or_default()
    }

    fn names(rows: &[Row]) -> Vec<&str> {
        rows.iter()
            .filter_map(|r| r.get("name").and_then(Value::as_str))
            .collect()
    }

    /// Dua koneksi ke schema sementara yang sama, berisi role `r1`, `r2`, `r3`.
    fn stores(url: &str, reg: &Registry) -> Result<(PgStore, PgStore)> {
        let mut a = PgStore::temp_schema(url, reg)?;
        for name in ["r1", "r2", "r3"] {
            a.insert(ROLE, role(name))?;
        }
        let schema = a.schema().unwrap_or_default().replace('"', "\"\"");
        let mut b = PgStore::connect(url)?;
        b.execute(&format!("set search_path to \"{schema}\""))?;
        Ok((a, b))
    }

    fn lock(reg: &Registry, name: Option<&str>, lock: RowLock) -> Result<StoreQuery> {
        let meta = reg.get(ROLE)?;
        let conditions = match name {
            Some(n) => vec![condition(meta, &Filter::eq("name", n))?],
            None => Vec::new(),
        };
        Ok(StoreQuery {
            conditions,
            order: order(meta, Some("name"))?,
            lock: Some(lock),
            ..StoreQuery::default()
        })
    }

    fn by_name(name: &str) -> [(&str, Value); 1] {
        [("name", Value::from(name))]
    }

    #[test]
    fn nowait_and_skip_locked() -> Result<()> {
        let Ok(url) = std::env::var(TEST_PG_URL) else {
            return Ok(());
        };
        let mut reg = Registry::default();
        reg.load_json(frappe_core::CORE_DOCTYPE_JSON)?;
        let (mut a, mut b) = stores(&url, &reg)?;
        a.begin()?;
        assert_eq!(names(&a.find_for_update(ROLE, &by_name("r1"))?), ["r1"]);

        let nowait = b.query(ROLE, &lock(&reg, Some("r1"), RowLock::NoWait)?);
        assert!(matches!(nowait, Err(Error::LockTimeout(_))), "{nowait:?}");
        let free = b.query(ROLE, &lock(&reg, None, RowLock::SkipLocked)?)?;
        assert_eq!(names(&free), ["r2", "r3"], "r1 sedang dikunci A");
        assert_eq!(
            names(&b.query(ROLE, &lock(&reg, Some("r2"), RowLock::NoWait)?)?),
            ["r2"]
        );

        a.rollback()?;
        assert_eq!(
            names(&b.query(ROLE, &lock(&reg, Some("r1"), RowLock::NoWait)?)?),
            ["r1"],
            "kunci lepas setelah transaksi A selesai"
        );
        Ok(())
    }

    /// A mengunci r1 lalu r2, B mengunci r2 lalu r1: PostgreSQL membatalkan salah satu dengan `40P01`
    /// ([`Error::Deadlock`]); yang lain lanjut setelah korban rollback.
    #[test]
    fn deadlock_is_detected_and_retryable() -> Result<()> {
        let Ok(url) = std::env::var(TEST_PG_URL) else {
            return Ok(());
        };
        let mut reg = Registry::default();
        reg.load_json(frappe_core::CORE_DOCTYPE_JSON)?;
        let (mut a, mut b) = stores(&url, &reg)?;
        a.begin()?;
        b.begin()?;
        a.find_for_update(ROLE, &by_name("r1"))?;
        b.find_for_update(ROLE, &by_name("r2"))?;
        let (from_a, from_b) = std::thread::scope(|scope| {
            let worker = scope.spawn(|| {
                let out = b.find_for_update(ROLE, &by_name("r1"));
                let end = if out.is_err() { b.rollback() } else { b.commit() };
                end.and(out)
            });
            std::thread::sleep(std::time::Duration::from_millis(300));
            let out = a.find_for_update(ROLE, &by_name("r2"));
            let end = if out.is_err() { a.rollback() } else { a.commit() };
            let from_a = end.and(out);
            (
                from_a,
                worker
                    .join()
                    .unwrap_or_else(|_| Err(Error::validation("thread B panik"))),
            )
        });
        let results = [&from_a, &from_b];
        let deadlocked = results
            .iter()
            .filter(|r| matches!(r, Err(Error::Deadlock(_))))
            .count();
        assert_eq!(deadlocked, 1, "A: {from_a:?}, B: {from_b:?}");
        assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
        assert!(results.iter().any(|r| matches!(r, Err(e) if e.is_retryable())));
        Ok(())
    }
}
