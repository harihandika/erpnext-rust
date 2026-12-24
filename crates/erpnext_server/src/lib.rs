//! Server ERPNext Rust untuk satu site, dijalankan dari folder `frappe-bench/sites` seperti gunicorn Frappe.
//!
//! - Site config dibaca dari `<sites>/common_site_config.json` dan `<sites>/<site>/site_config.json`.
//! - Koneksi PostgreSQL dipinjam dari pool ([`PgDatabase`], `--db-pool`) dan dipakai ulang antarpermintaan.
//! - `/api/resource` dan `/api/method` dilayani [`frappe_http`]. Dengan `--upstream`, rute yang belum diport
//!   diteruskan ke gunicorn Python.
//! - Dengan `--scheduler`, thread scheduler menjalankan job Rust dan meneruskan job Python lewat `bench execute`
//!   (ADR-003: proses `bench schedule` Python harus dimatikan).
//! - Ctrl+C atau SIGTERM menghentikan server setelah permintaan yang sedang berjalan selesai.

use std::error::Error as StdError;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, mpsc};

use frappe_core::conf::{DbConfig, SiteConfig};
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::pg::PgPool;
use frappe_core::scheduler::{self, BenchForwarder, SchedulerSettings};
use frappe_core::{Error, Registry, Result, Store};
use frappe_http::{App, Database};

/// Alamat bawaan. Port 8001 agar tidak bentrok dengan gunicorn Frappe di 8000.
pub const DEFAULT_BIND: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8001);

/// Jumlah koneksi PostgreSQL bawaan per proses.
pub const DEFAULT_DB_POOL: usize = 16;

/// Bantuan baris perintah.
pub const USAGE: &str = "\
Pemakaian: erpnext-server [opsi]

  --site NAMA          site yang dilayani (bawaan: default_site di common_site_config.json, lalu currentsite.txt)
  --sites-path FOLDER  folder sites bench (bawaan: folder kerja)
  --bind ALAMAT        alamat dengar (bawaan: 127.0.0.1:8001)
  --upstream URL       teruskan rute yang belum diport ke Python, mis. http://127.0.0.1:8000
  --scheduler          jalankan scheduler (matikan `bench schedule` Python, lihat ADR-003)
  --bench-dir FOLDER   folder frappe-bench untuk `bench execute` (bawaan: induk folder sites)
  --db-pool N          koneksi PostgreSQL paling banyak (bawaan: 16)
  -h, --help           tampilkan bantuan ini

Level log diatur lewat RUST_LOG, mis. RUST_LOG=info,frappe_http=debug.";

/// Argumen baris perintah.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Args {
    /// `--site`.
    pub site: Option<String>,
    /// `--sites-path`.
    pub sites_path: PathBuf,
    /// `--bind`.
    pub bind: SocketAddr,
    /// `--upstream`.
    pub upstream: Option<String>,
    /// `--scheduler`.
    pub scheduler: bool,
    /// `--bench-dir`.
    pub bench_dir: Option<PathBuf>,
    /// `--db-pool`.
    pub db_pool: usize,
}

impl Default for Args {
    fn default() -> Self {
        Args {
            site: None,
            sites_path: PathBuf::from("."),
            bind: DEFAULT_BIND,
            upstream: None,
            scheduler: false,
            bench_dir: None,
            db_pool: DEFAULT_DB_POOL,
        }
    }
}

impl Args {
    /// Mengurai argumen (tanpa nama program). `Ok(None)` berarti `--help`. Nilai boleh ditulis `--opsi nilai` atau
    /// `--opsi=nilai`.
    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Option<Args>> {
        let mut out = Args::default();
        let mut it = args.into_iter();
        while let Some(arg) = it.next() {
            let (flag, inline) = match arg.split_once('=') {
                Some((flag, value)) if flag.starts_with("--") => (flag.to_string(), Some(value.to_string())),
                _ => (arg.clone(), None),
            };
            let mut value = || {
                inline
                    .clone()
                    .or_else(|| it.next())
                    .ok_or_else(|| Error::validation(format!("{flag} butuh nilai")))
            };
            match flag.as_str() {
                "--site" => out.site = Some(value()?),
                "--sites-path" => out.sites_path = PathBuf::from(value()?),
                "--bind" => {
                    let bind = value()?;
                    out.bind = bind
                        .parse()
                        .map_err(|_| Error::validation(format!("Alamat tidak valid: {bind}")))?;
                }
                "--upstream" => out.upstream = Some(value()?),
                "--bench-dir" => out.bench_dir = Some(PathBuf::from(value()?)),
                "--db-pool" => {
                    let size = value()?;
                    out.db_pool = size
                        .parse()
                        .ok()
                        .filter(|n| *n > 0)
                        .ok_or_else(|| Error::validation(format!("Ukuran pool tidak valid: {size}")))?;
                }
                "--scheduler" => out.scheduler = true,
                "-h" | "--help" => return Ok(None),
                other => return Err(Error::validation(format!("Argumen tidak dikenal: {other}"))),
            }
        }
        Ok(Some(out))
    }

    /// Site yang dilayani: `--site`, lalu `default_site` di `common_site_config.json`, lalu `currentsite.txt`.
    pub fn resolve_site(&self) -> Result<String> {
        if let Some(site) = &self.site {
            return Ok(site.clone());
        }
        let common = self.sites_path.join("common_site_config.json");
        if let Ok(text) = std::fs::read_to_string(&common) {
            let conf: Value = serde_json::from_str(&text)?;
            if let Some(site) = conf["default_site"].as_str().filter(|s| !s.is_empty()) {
                return Ok(site.to_string());
            }
        }
        std::fs::read_to_string(self.sites_path.join("currentsite.txt"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                Error::validation(format!(
                    "Site tidak ditentukan: pakai --site, default_site, atau currentsite.txt di {}",
                    self.sites_path.display()
                ))
            })
    }

    /// Folder bench untuk `bench execute`: `--bench-dir`, atau induk folder sites.
    pub fn bench_dir(&self) -> PathBuf {
        self.bench_dir
            .clone()
            .unwrap_or_else(|| self.sites_path.join(".."))
    }
}

/// Koneksi PostgreSQL dari pool site ([`PgPool`]; koneksi dibuat dengan `db_*` site config).
#[derive(Debug, Clone)]
pub struct PgDatabase(pub Arc<PgPool>);

impl Database for PgDatabase {
    fn connect(&self) -> Result<Box<dyn Store>> {
        Ok(Box::new(self.0.get()?))
    }
}

/// Registri semua modul yang sudah diport: DocType inti Frappe, Quality, Accounts, Stock, Selling, Buying, dan
/// mesin transaksi. CRUD DocType yang punya controller di sini dilayani Rust, bukan Python.
pub fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(frappe_core::CORE_DOCTYPE_JSON)?;
    // Custom Field dan Property Setter site ikut berlaku untuk DocType yang dilayani Rust.
    reg.load_json(frappe_core::custom::DOCTYPE_JSON)?;
    // Hanya metadata (tanpa controller): CRUD DocType ini tetap dilayani Python, sedangkan endpoint dan link
    // search, yang membaca metadata ini, dilayani Rust.
    for json in [
        erp_setup::DOCTYPE_JSON,
        erp_party::DOCTYPE_JSON,
        erp_manufacturing::DOCTYPE_JSON,
        erp_projects::DOCTYPE_JSON,
        erp_crm::DOCTYPE_JSON,
    ] {
        reg.load_json(json)?;
    }
    erp_quality::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    erp_stock_core::register(&mut reg)?;
    erp_stock::register(&mut reg)?;
    // Sekaligus mendaftarkan mesin transaksi (`erp_transactions`).
    erp_accounts::register(&mut reg)?;
    erp_selling::register(&mut reg)?;
    erp_buying::register(&mut reg)?;
    frappe_core::method::register(&mut reg);
    Ok(reg)
}

/// Site config, koneksi database (dicek sekali), dan state HTTP untuk `site`.
pub fn build_app(args: &Args, site: &str) -> Result<App> {
    let conf = SiteConfig::load(&args.sites_path, site)?;
    let db = PgDatabase(Arc::new(PgPool::new(DbConfig::from_conf(&conf)?, args.db_pool)));
    drop(db.connect()?);
    let registry = registry()?;
    match &args.upstream {
        Some(upstream) => {
            let uri = upstream
                .parse()
                .map_err(|_| Error::validation(format!("Upstream tidak valid: {upstream}")))?;
            App::with_upstream(registry, conf, db, &uri)
        }
        None => Ok(App::new(registry, conf, db)),
    }
}

/// Menjalankan server (dan scheduler bila diminta) sampai Ctrl+C atau SIGTERM.
pub fn run(args: &Args) -> std::result::Result<(), Box<dyn StdError>> {
    let site = args.resolve_site()?;
    let app = build_app(args, &site)?;
    let (stop, stopped) = mpsc::channel::<()>();
    let scheduler = if args.scheduler {
        let app = app.clone();
        let settings = SchedulerSettings::from_conf(site.as_str(), app.conf().clone());
        let forwarder = BenchForwarder::new(args.bench_dir(), site.as_str());
        let thread = std::thread::Builder::new()
            .name("scheduler".into())
            .spawn(move || {
                let connect = || app.database().connect();
                scheduler::run_loop(app.registry(), &settings, &connect, Some(forwarder), &stopped);
            })?;
        Some(thread)
    } else {
        None
    };
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    let served = runtime.block_on(async {
        let listener = tokio::net::TcpListener::bind(args.bind).await?;
        tracing::info!(%site, addr = %args.bind, upstream = args.upstream.as_deref().unwrap_or(""), "server berjalan");
        frappe_http::serve_with_shutdown(listener, app.clone(), shutdown_signal()).await
    });
    // Koneksi PostgreSQL tidak boleh di-drop di dalam runtime; runtime ditutup dulu, lalu thread scheduler.
    drop(runtime);
    drop(stop);
    if let Some(thread) = scheduler {
        if thread.join().is_err() {
            tracing::error!("thread scheduler panik");
        }
    }
    drop(app);
    served?;
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(e) = tokio::signal::ctrl_c().await {
            tracing::error!(error = %e, "Ctrl+C tidak bisa dipantau");
            std::future::pending::<()>().await;
        }
    };
    tokio::select! {
        () = ctrl_c => {}
        () = terminate() => {}
    }
    tracing::info!("berhenti: menunggu permintaan yang sedang berjalan");
}

#[cfg(unix)]
async fn terminate() {
    use tokio::signal::unix::{SignalKind, signal};
    match signal(SignalKind::terminate()) {
        Ok(mut term) => {
            term.recv().await;
        }
        Err(e) => {
            tracing::error!(error = %e, "SIGTERM tidak bisa dipantau");
            std::future::pending::<()>().await;
        }
    }
}

#[cfg(not(unix))]
async fn terminate() {
    std::future::pending::<()>().await;
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    /// Folder sementara berisi `files` (path relatif -> isi) untuk tes, dihapus saat di-drop.
    struct TempSites(PathBuf);

    impl TempSites {
        fn new(name: &str, files: &[(&str, &str)]) -> Result<TempSites> {
            let dir = std::env::temp_dir().join(format!("erpnext_server_{name}_{}", std::process::id()));
            let io = |e: std::io::Error| Error::validation(e.to_string());
            for (path, text) in files {
                let path = dir.join(path);
                std::fs::create_dir_all(path.parent().unwrap_or(&dir)).map_err(io)?;
                std::fs::write(path, text).map_err(io)?;
            }
            std::fs::create_dir_all(&dir).map_err(io)?;
            Ok(TempSites(dir))
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempSites {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn parse(args: &[&str]) -> Result<Option<Args>> {
        Args::parse(args.iter().map(|a| (*a).to_string()))
    }

    #[test]
    fn arguments() -> Result<()> {
        assert_eq!(parse(&[])?, Some(Args::default()));
        let args = parse(&[
            "--site",
            "erp.local",
            "--sites-path=/bench/sites",
            "--bind",
            "0.0.0.0:9000",
            "--upstream=http://127.0.0.1:8000",
            "--scheduler",
            "--db-pool=4",
        ])?
        .unwrap_or_default();
        assert_eq!(args.site.as_deref(), Some("erp.local"));
        assert_eq!(args.sites_path, PathBuf::from("/bench/sites"));
        assert_eq!(args.bind, SocketAddr::from(([0, 0, 0, 0], 9000)));
        assert_eq!(args.upstream.as_deref(), Some("http://127.0.0.1:8000"));
        assert!(args.scheduler);
        assert_eq!(args.db_pool, 4);
        assert_eq!(Args::default().db_pool, DEFAULT_DB_POOL);
        assert_eq!(args.bench_dir(), PathBuf::from("/bench/sites").join(".."));
        assert_eq!(parse(&["--scheduler", "--help"])?, None);
        let error = |args: &[&str]| parse(args).err().map(|e| e.to_string()).unwrap_or_default();
        assert_eq!(error(&["--site"]), "--site butuh nilai");
        assert_eq!(error(&["--bind", "localhost"]), "Alamat tidak valid: localhost");
        assert_eq!(error(&["--port", "1"]), "Argumen tidak dikenal: --port");
        assert_eq!(error(&["--db-pool", "0"]), "Ukuran pool tidak valid: 0");
        Ok(())
    }

    #[test]
    fn site_from_flag_default_site_or_currentsite() -> Result<()> {
        let sites = TempSites::new(
            "default_site",
            &[
                ("common_site_config.json", r#"{"default_site": "erp.local"}"#),
                ("currentsite.txt", "lain.local"),
            ],
        )?;
        let args = |site: Option<&str>, dir: &Path| Args {
            site: site.map(str::to_string),
            sites_path: dir.to_path_buf(),
            ..Args::default()
        };
        assert_eq!(args(Some("x.local"), sites.path()).resolve_site()?, "x.local");
        assert_eq!(args(None, sites.path()).resolve_site()?, "erp.local");
        let current = TempSites::new("currentsite", &[("currentsite.txt", "lain.local\n")])?;
        assert_eq!(args(None, current.path()).resolve_site()?, "lain.local");
        let empty = TempSites::new("empty", &[])?;
        assert!(args(None, empty.path()).resolve_site().is_err());
        Ok(())
    }

    #[test]
    fn registry_has_ported_modules() -> Result<()> {
        let reg = registry()?;
        assert!(reg.resource("Quality Procedure").is_some());
        assert!(reg.method(erp_quality::api::ADD_NODE).is_some());
        assert!(reg.get("System Settings").is_ok());
        assert!(reg.method("erpnext.controllers.queries.item_query").is_some());
        assert!(reg.method("run_doc_method").is_some());
        for doctype in [
            "Account",
            "Sales Invoice",
            "Purchase Invoice",
            "Payment Entry",
            "Item",
            "Stock Entry",
            "Delivery Note",
            "Purchase Receipt",
            "Sales Order",
            "Purchase Order",
        ] {
            assert!(reg.resource(doctype).is_some(), "{doctype}");
        }
        assert!(
            reg.resource("Company").is_none(),
            "Setup belum didaftarkan: CRUD Company tetap di Python"
        );
        Ok(())
    }

    #[test]
    fn missing_site_config_is_reported() -> Result<()> {
        let sites = TempSites::new("missing", &[])?;
        let args = Args {
            sites_path: sites.path().to_path_buf(),
            ..Args::default()
        };
        let error = build_app(&args, "erp.local")
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default();
        assert_eq!(error, "erp.local does not exist.");
        Ok(())
    }
}
