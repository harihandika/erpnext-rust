//! Pembanding untuk `tools/bench/stock_reports.py` di site uji. Panggil laporan langsung karena rute
//! `frappe.desk.query_report.run` di server dengan upstream masih dilayani Python.

use std::path::Path;
use std::time::Instant;

use frappe_core::conf::{DbConfig, SiteConfig};
use frappe_core::meta::serde_json;
use frappe_core::{Ctx, PgStore, Row, report, site};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let name = std::env::args().nth(1).ok_or("Nama site uji diperlukan")?;
    let filters: Row = serde_json::from_reader(std::io::stdin().lock())?;
    let conf = SiteConfig::load(Path::new("."), &name)?;
    let mut store = PgStore::connect_site(&DbConfig::from_conf(&conf)?)?;
    let registry = erpnext_server::registry()?;
    let mut ctx = Ctx::new(&mut store, &registry, "Administrator");
    site::apply_system_settings(&mut ctx)?;

    let mut results = Row::new();
    for report in ["Stock Balance", "Stock Ledger"] {
        let mut samples = Vec::new();
        // Pemanasan dan lima pengukuran. Koneksi, registri dan serialisasi di luar waktu laporan.
        for _ in 0..=5 {
            let start = Instant::now();
            let out = ctx.transaction_with(false, |ctx| report::run(ctx, report, &filters))?;
            samples.push((start.elapsed().as_secs_f64() * 1000.0, out.result));
        }
        results.insert(report.into(), serde_json::to_value(samples)?);
    }
    println!("{}", serde_json::to_string(&results)?);
    Ok(())
}
