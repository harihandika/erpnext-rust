//! Pembanding untuk `tools/bench/stock_reports.py` di site uji. Panggil laporan langsung karena rute
//! `frappe.desk.query_report.run` di server dengan upstream masih dilayani Python.

use std::path::Path;
use std::time::Instant;

use frappe_core::conf::{DbConfig, SiteConfig};
use frappe_core::meta::serde_json::{self, json};
use frappe_core::{Ctx, PgStore, Row, report, site};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let name = args.next().ok_or("Nama site uji diperlukan")?;
    let samples: usize = args.next().ok_or("Jumlah pengukuran diperlukan")?.parse()?;
    let filters: Row = serde_json::from_reader(std::io::stdin().lock())?;
    let conf = SiteConfig::load(Path::new("."), &name)?;
    let mut store = PgStore::connect_site(&DbConfig::from_conf(&conf)?)?;
    let registry = erpnext_server::registry()?;
    let mut ctx = Ctx::new(&mut store, &registry, "Administrator");
    site::apply_system_settings(&mut ctx)?;

    let mut results = Row::new();
    for report in args {
        // Pemanasan lalu `samples` pengukuran. Koneksi, registri dan serialisasi di luar waktu laporan.
        let mut times = Vec::new();
        let mut first: Option<Vec<Row>> = None;
        for _ in 0..=samples {
            let start = Instant::now();
            let out = ctx.transaction_with(false, |ctx| report::run(ctx, &report, &filters))?;
            times.push(start.elapsed().as_secs_f64() * 1000.0);
            // Cukup satu salinan hasil, karena laporan bisa memuat puluhan ribu baris.
            if first.as_ref().is_some_and(|rows| *rows != out.result) {
                return Err(format!("{report}: isi laporan berubah antar-pengukuran").into());
            }
            first = Some(out.result);
        }
        results.insert(report, json!({"ms": times, "result": first}));
    }
    println!("{}", serde_json::to_string(&results)?);
    Ok(())
}
