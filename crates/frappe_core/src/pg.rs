//! [`Store`] untuk PostgreSQL pada database ERPNext (FRM-03-001; ADR-001 dan ADR-002). Butuh fitur `postgres`.
//!
//! - Kolom tiap tabel dibaca dari `information_schema` (seperti `frappe.db.get_table_columns`). Karena itu
//!   custom field ikut tersimpan, dan kunci yang bukan kolom (tabel anak, `doctype`) diabaikan.
//! - Nilai dikirim dan dibaca sebagai teks lalu di-cast oleh PostgreSQL. Dengan begitu satu jalur kode
//!   melayani semua tipe kolom. Hasil baca dinormalkan ke format yang sama dengan `document::to_row`
//!   (desimal tanpa nol di belakang, waktu dengan 6 digit mikrodetik).
//! - Single DocType disimpan di `tabSingles` (`doctype`, `field`, `value` teks), seperti Frappe (FRM-03-004).
//! - [`PgPool`] memakai ulang koneksi site antarpermintaan. Cache kolom dikosongkan tiap [`COLUMNS_TTL`] (10 detik),
//!   jadi kolom baru dari `bench migrate` atau custom field terlihat paling lambat sebesar itu.

use std::collections::{HashMap, HashSet};
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use frappe_meta::chrono::{NaiveDateTime, NaiveTime};
use frappe_meta::rust_decimal::Decimal;
use frappe_meta::serde_json::Value;
use postgres::error::SqlState;
use postgres::types::ToSql;
use postgres::{Client, NoTls};

use crate::conf::DbConfig;
use crate::query::{Condition, Kind, Op, RowLock, StoreQuery};
use crate::schema::{
    CurrentColumn, Dialect, alter_table, auth_table, create_table, series_table, sessions_table,
    singles_table,
};
use crate::store::{Filters, Row, SessionRow, Store, single_text};
use crate::{Error, Registry, Result};

/// `(nama kolom, udt_name)`, mis. `("qty", "numeric")`.
type Columns = Arc<[(String, String)]>;

// `find` mengurutkan kolom hasil `idx::text` secara leksikografis. Urutan ini juga memutus
// seri pada laporan yang mengurutkan ulang hasilnya secara stabil di Rust.
const FIND_ORDER: &str = " order by idx, name";

/// Koneksi PostgreSQL yang memenuhi [`Store`].
pub struct PgStore {
    client: Client,
    columns: HashMap<String, Columns>,
    /// Kapan cache `columns` terakhir dikosongkan; dipakai pool untuk membatasi umur cache.
    columns_since: Instant,
    /// DocType yang kolomnya sudah dibaca sejak koneksi diambil; tulisan hanya memakai daftar kolom seperti ini.
    fresh: HashSet<String>,
    /// Ada transaksi terbuka (antara `begin` dan `commit`/`rollback`); cache baris hanya dipakai di sini.
    in_txn: bool,
    /// Hasil `find` dengan satu filter `name`, per `(doctype, name)`, selama satu transaksi. Dibuang saat tulis ke
    /// DocType itu, SQL mentah, `begin`, `commit`, `rollback`, dan saat koneksi diambil dari pool.
    rows: HashMap<(String, String), Vec<Row>>,
    temp_schema: Option<String>,
}

impl std::fmt::Debug for PgStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PgStore")
            .field("temp_schema", &self.temp_schema)
            .finish_non_exhaustive()
    }
}

/// Error driver ke [`Error`]. Seperti `PostgresExceptionUtil.is_deadlocked`/`is_timedout`: deadlock dan
/// serialization failure menjadi [`Error::Deadlock`], lock tidak tersedia dan query dibatalkan menjadi
/// [`Error::LockTimeout`].
fn db(e: postgres::Error) -> Error {
    let message = e.as_db_error().map_or_else(|| e.to_string(), ToString::to_string);
    match e.code() {
        Some(c) if *c == SqlState::T_R_DEADLOCK_DETECTED || *c == SqlState::T_R_SERIALIZATION_FAILURE => {
            Error::Deadlock(message)
        }
        Some(c) if *c == SqlState::LOCK_NOT_AVAILABLE || *c == SqlState::QUERY_CANCELED => {
            Error::LockTimeout(message)
        }
        _ => Error::Database(message),
    }
}

fn quote(ident: &str) -> String {
    format!("\"{}\"", ident.replace('"', "\"\""))
}

fn table(doctype: &str) -> String {
    quote(&format!("tab{doctype}"))
}

/// Placeholder bertipe teks yang di-cast ke tipe kolom, mis. `$2::text::numeric`.
fn param(n: usize, udt: &str) -> String {
    format!("${n}::text::{udt}")
}

/// Nilai JSON ke teks parameter. String kosong menjadi NULL untuk kolom non-teks (seperti `get_valid_dict`).
fn to_text(v: &Value, udt: &str) -> Option<String> {
    let s = match v {
        Value::Null => return None,
        Value::String(s) => s.clone(),
        Value::Bool(b) => u8::from(*b).to_string(),
        other => other.to_string(),
    };
    (!s.is_empty() || matches!(udt, "varchar" | "text" | "bpchar")).then_some(s)
}

/// Teks dari PostgreSQL ke nilai JSON dalam format `document::to_row`.
fn from_text(v: Option<String>, udt: &str) -> Value {
    let Some(s) = v else { return Value::Null };
    let reformat = |parsed: Option<String>| Value::String(parsed.unwrap_or_else(|| s.clone()));
    match udt {
        "int2" | "int4" | "int8" => s
            .parse::<i64>()
            .map_or_else(|_| Value::String(s.clone()), Value::from),
        "numeric" | "float4" | "float8" => {
            reformat(Decimal::from_str(&s).ok().map(|d| d.normalize().to_string()))
        }
        "timestamp" => reformat(
            NaiveDateTime::parse_from_str(&s, "%Y-%m-%d %H:%M:%S%.f")
                .ok()
                .map(|t| t.format("%Y-%m-%d %H:%M:%S%.6f").to_string()),
        ),
        "time" => reformat(
            NaiveTime::parse_from_str(&s, "%H:%M:%S%.f")
                .ok()
                .map(|t| t.format("%H:%M:%S%.6f").to_string()),
        ),
        "bool" => Value::from(i64::from(s == "true")),
        _ => Value::String(s),
    }
}

/// Nilai kolom `column`. Nama `autoincrement` (bigint) tetap teks, seperti nama dokumen lain di `frappe_core`.
fn column_value(column: &str, v: Option<String>, udt: &str) -> Value {
    match v {
        Some(name) if column == "name" => Value::String(name),
        v => from_text(v, udt),
    }
}

/// Klausa `where` dari filter kesamaan. Kolom yang tidak ada dianggap NULL, seperti di `MemoryStore`.
fn where_clause(cols: &[(String, String)], filters: Filters<'_>, params: &mut Vec<Option<String>>) -> String {
    let parts: Vec<String> = filters
        .iter()
        .filter_map(|(k, v)| match cols.iter().find(|(c, _)| c == k) {
            None if v.is_null() => None,
            None => Some("false".into()),
            Some(_) if v.is_null() => Some(format!("{} is null", quote(k))),
            Some((_, udt)) => {
                params.push(to_text(v, udt));
                Some(format!("{} = {}", quote(k), param(params.len(), udt)))
            }
        })
        .collect();
    if parts.is_empty() {
        String::new()
    } else {
        format!(" where {}", parts.join(" and "))
    }
}

/// SQL satu [`Condition`] dengan parameter bertipe kolom. Kolom yang tidak ada di tabel dianggap NULL; kolom JSON
/// dan operator `like` dibandingkan sebagai teks (`_cast_json_column`, `Cast(..., "varchar")`).
fn condition_sql(cols: &[(String, String)], c: &Condition, params: &mut Vec<Option<String>>) -> String {
    let (column, udt) = match cols.iter().find(|(name, _)| *name == c.column) {
        Some((name, udt)) if c.kind != Kind::Json => (quote(name), udt.as_str()),
        Some((name, _)) => (format!("{}::text", quote(name)), "text"),
        None => ("null::text".to_string(), "text"),
    };
    let expr = match &c.fallback {
        Some(f) => {
            params.push(to_text(f, udt));
            format!("coalesce({column}, {})", param(params.len(), udt))
        }
        None => column.clone(),
    };
    let textual = matches!(c.op, Op::Like | Op::NotLike);
    let (expr, udt) = if textual {
        (format!("({expr})::text"), "text")
    } else {
        (expr, udt)
    };
    let mut bind = |v: &Value| {
        params.push(to_text(v, udt));
        param(params.len(), udt)
    };
    let first = c.values.first().cloned().unwrap_or(Value::Null);
    let compare = |op: &str, bind: &mut dyn FnMut(&Value) -> String| format!("{expr} {op} {}", bind(&first));
    match c.op {
        Op::Always(true) => "true".into(),
        Op::Always(false) => "false".into(),
        Op::IsNull => format!("{column} is null"),
        Op::IsNotNull => format!("{column} is not null"),
        Op::NullOrEq => format!("({column} is null or {column} = {})", bind(&first)),
        Op::Eq => compare("=", &mut bind),
        Op::Ne => compare("<>", &mut bind),
        Op::Lt => compare("<", &mut bind),
        Op::Gt => compare(">", &mut bind),
        Op::Le => compare("<=", &mut bind),
        Op::Ge => compare(">=", &mut bind),
        Op::Like => compare("ilike", &mut bind),
        Op::NotLike => compare("not like", &mut bind),
        // Dua daftar panjang (misalnya item dan gudang) bisa melewati 65.535 parameter. Kirim setiap
        // daftar besar sebagai satu parameter JSON; setiap nama tetap dibandingkan di PostgreSQL.
        Op::In
            if c.values.len() > 30_000
                && matches!(udt, "text" | "varchar")
                && c.values.iter().all(Value::is_string) =>
        {
            let list = bind(&Value::Array(c.values.clone()));
            format!("{expr} in (select json_array_elements_text({list}::json))")
        }
        Op::In | Op::NotIn => {
            let list: Vec<String> = c.values.iter().map(&mut bind).collect();
            let op = if c.op == Op::In { "in" } else { "not in" };
            format!("{expr} {op} ({})", list.join(", "))
        }
        Op::Between => match c.values.as_slice() {
            [from, to] => format!("{expr} between {} and {}", bind(from), bind(to)),
            _ => "false".into(),
        },
    }
}

impl PgStore {
    /// Sambungkan ke `url`, mis. `postgres://user:pass@localhost/erpnext`.
    pub fn connect(url: &str) -> Result<Self> {
        Ok(Self::new(Client::connect(url, NoTls).map_err(db)?))
    }

    /// Sambungkan ke database site seperti `PostgresDatabase.get_connection` Frappe: `search_path` ke `db_schema` dan
    /// isolasi `REPEATABLE READ` untuk sesi ini. Hanya `db_type` `postgres`; tanpa TLS.
    pub fn connect_site(site: &DbConfig) -> Result<Self> {
        if site.db_type != "postgres" {
            return Err(Error::Database(format!(
                "db_type {} belum didukung; hanya postgres",
                site.db_type
            )));
        }
        let host = match site.socket.as_deref() {
            Some(socket) if site.host.is_empty() => socket,
            _ => site.host.as_str(),
        };
        let mut config = postgres::Config::new();
        config
            .host(host)
            .port(site.port)
            .user(&site.user)
            .dbname(&site.name);
        if let Some(password) = &site.password {
            config.password(password);
        }
        let mut store = Self::new(config.connect(NoTls).map_err(db)?);
        store.execute(&format!(
            "set search_path to {}; set session characteristics as transaction isolation level repeatable read",
            quote(&site.schema)
        ))?;
        Ok(store)
    }

    /// Bungkus koneksi yang sudah ada (mis. dari pool).
    pub fn new(client: Client) -> Self {
        PgStore {
            client,
            columns: HashMap::new(),
            columns_since: Instant::now(),
            fresh: HashSet::new(),
            in_txn: false,
            rows: HashMap::new(),
            temp_schema: None,
        }
    }

    /// Skema baru yang dihapus saat `drop`, berisi `tabSeries`, `tabSingles`, dan tabel semua DocType non-Single di
    /// registri.
    /// Untuk tes yang berjalan paralel di satu database.
    pub fn temp_schema(url: &str, registry: &Registry) -> Result<Self> {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let mut s = Self::connect(url)?;
        let schema = format!(
            "frappe_test_{}_{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        );
        s.execute(&format!(
            "create schema {0}; set search_path to {0}",
            quote(&schema)
        ))?;
        s.temp_schema = Some(schema);
        let mut ddl = vec![
            series_table(Dialect::Postgres),
            singles_table(Dialect::Postgres),
            auth_table(Dialect::Postgres),
            sessions_table(Dialect::Postgres),
        ];
        for dt in registry.doctypes().filter(|d| !d.issingle) {
            ddl.extend(create_table(dt, Dialect::Postgres));
        }
        // Satu batch adalah satu transaksi yang memegang kunci semua objek yang dibuatnya. Semua tabel sekaligus
        // menghabiskan tabel kunci server ("out of shared memory") begitu registrinya besar, jadi dipecah.
        for chunk in ddl.chunks(DDL_CHUNK) {
            s.execute(&chunk.join(";\n"))?;
        }
        Ok(s)
    }

    /// Schema sementara dari [`PgStore::temp_schema`], mis. untuk membuka koneksi kedua ke tabel yang sama di tes.
    pub fn schema(&self) -> Option<&str> {
        self.temp_schema.as_deref()
    }

    /// Jalankan SQL mentah (DDL, fixture). Bukan untuk kode modul (ADR-001).
    pub fn execute(&mut self, sql: &str) -> Result<()> {
        self.columns.clear();
        self.rows.clear();
        self.client.batch_execute(sql).map_err(db)
    }

    /// Buang baris DocType `doctype` dari cache baris.
    fn forget(&mut self, doctype: &str) {
        if !self.rows.is_empty() {
            self.rows.retain(|(dt, _), _| dt != doctype);
        }
    }

    /// Kolom tabel `table` di skema aktif, seperti `get_table_columns_description` Postgres Frappe, ditambah nama
    /// constraint/index unik untuk dihapus bila field tidak lagi unik.
    pub fn table_columns_description(&mut self, table: &str) -> Result<Vec<CurrentColumn>> {
        let rows = self
            .client
            .query(
                "select a.column_name::text, \
                   (case lower(a.data_type) \
                     when 'character varying' then concat('varchar(', a.character_maximum_length, ')') \
                     when 'timestamp without time zone' then 'timestamp' \
                     when 'time without time zone' then concat('time(', a.datetime_precision, ')') \
                     when 'integer' then 'int' \
                     when 'numeric' then concat('decimal(', a.numeric_precision, ',', a.numeric_scale, ')') \
                     else a.data_type::text end)::text, \
                   coalesce(bool_or(not b.is_unique), false), \
                   split_part(a.column_default::text, '::', 1), \
                   coalesce(bool_or(b.is_unique and not b.is_primary), false), \
                   coalesce(a.is_nullable::text = 'NO', false), \
                   coalesce(a.is_generated::text = 'ALWAYS', false), \
                   max(b.constraint_name) filter (where b.is_unique and not b.is_primary), \
                   max(b.index_name) filter (where b.is_unique and not b.is_primary) \
                 from information_schema.columns a \
                 left join ( \
                   select att.attname::text as column_name, i.indisunique as is_unique, \
                     i.indisprimary as is_primary, ic.relname::text as index_name, \
                     con.conname::text as constraint_name \
                   from pg_index i \
                   join pg_class tc on tc.oid = i.indrelid \
                   join pg_class ic on ic.oid = i.indexrelid \
                   join pg_am am on am.oid = ic.relam \
                   join pg_namespace n on n.oid = tc.relnamespace \
                   join pg_attribute att on att.attrelid = tc.oid and att.attnum = i.indkey[0] \
                   left join pg_constraint con on con.conindid = i.indexrelid and con.conrelid = tc.oid \
                   where tc.relname::text = $1::text and n.nspname = current_schema() \
                     and am.amname = 'btree' and i.indpred is null and i.indnatts = i.indnkeyatts \
                 ) b on b.column_name = a.column_name::text \
                 where a.table_name::text = $1::text and a.table_schema::text = current_schema() \
                 group by a.column_name, a.data_type, a.column_default, a.character_maximum_length, \
                   a.is_nullable, a.numeric_precision, a.numeric_scale, a.datetime_precision, a.is_generated \
                 order by a.column_name",
                &[&table],
            )
            .map_err(db)?;
        Ok(rows
            .iter()
            .map(|r| CurrentColumn {
                name: r.get(0),
                column_type: r.get(1),
                index: r.get(2),
                default: r.get::<_, Option<String>>(3).filter(|d| !d.is_empty()),
                unique: r.get(4),
                not_nullable: r.get(5),
                is_generated: r.get(6),
                unique_constraint: r.get(7),
                unique_index: r.get(8),
            })
            .collect())
    }

    /// `DBTable.sync()` untuk Postgres (FRM-03-002): buat tabel bila belum ada, selain itu samakan kolom, tipe,
    /// default, dan index dengan DocType ([`alter_table`]). Mengembalikan perintah yang dijalankan (kosong bila
    /// tabel sudah sesuai). Single dan DocType virtual tidak punya tabel.
    ///
    /// Di database bersama (ADR-001) skema tetap milik `bench migrate`; fungsi ini untuk DocType yang hanya ada di
    /// Rust dan untuk database uji.
    pub fn sync_table(&mut self, dt: &frappe_meta::DocType) -> Result<Vec<String>> {
        if dt.issingle || dt.is_virtual {
            return Ok(Vec::new());
        }
        let table = format!("tab{}", dt.name);
        let exists: bool = self
            .client
            .query_one(
                "select exists (select 1 from information_schema.tables \
                 where table_schema::text = current_schema() and table_name::text = $1::text)",
                &[&table],
            )
            .map_err(db)?
            .get(0);
        let sql = if exists {
            alter_table(dt, &self.table_columns_description(&table)?)
        } else {
            create_table(dt, Dialect::Postgres)
        };
        for statement in &sql {
            self.client.batch_execute(statement).map_err(db)?;
        }
        self.columns.remove(&dt.name);
        self.rows.clear();
        Ok(sql)
    }

    /// [`PgStore::sync_table`] untuk semua DocType di registri.
    pub fn sync_registry(&mut self, registry: &Registry) -> Result<Vec<String>> {
        let mut sql = Vec::new();
        for dt in registry.doctypes() {
            sql.extend(self.sync_table(dt)?);
        }
        Ok(sql)
    }

    /// `select` semua kolom dengan filter kesamaan; `suffix` mis. `" for update"`.
    fn select(&mut self, doctype: &str, filters: Filters<'_>, suffix: &str) -> Result<Vec<Row>> {
        let cols = self.columns(doctype)?;
        let mut params = Vec::new();
        let filter = where_clause(&cols, filters, &mut params);
        let select: Vec<String> = cols.iter().map(|(c, _)| format!("{}::text", quote(c))).collect();
        let sql = format!(
            "select {} from {}{filter}{FIND_ORDER}{suffix}",
            select.join(", "),
            table(doctype)
        );
        let refs: Vec<&(dyn ToSql + Sync)> = params.iter().map(|p| p as &(dyn ToSql + Sync)).collect();
        let rows = self.client.query(&sql, &refs).map_err(db)?;
        Ok(rows
            .iter()
            .map(|r| {
                cols.iter()
                    .enumerate()
                    .map(|(i, (c, udt))| (c.clone(), column_value(c, r.get(i), udt)))
                    .collect()
            })
            .collect())
    }

    fn columns(&mut self, doctype: &str) -> Result<Columns> {
        if let Some(c) = self.columns.get(doctype) {
            return Ok(c.clone());
        }
        let rows = self
            .client
            .query(
                // `pg_catalog`, bukan `information_schema`: view itu butuh sekitar 2 ms untuk direncanakan.
                "select a.attname::text, t.typname::text from pg_attribute a \
                 join pg_class c on c.oid = a.attrelid join pg_namespace n on n.oid = c.relnamespace \
                 join pg_type t on t.oid = a.atttypid \
                 where n.nspname = current_schema() and c.relname = $1 and a.attnum > 0 \
                 and not a.attisdropped order by a.attnum",
                &[&format!("tab{doctype}")],
            )
            .map_err(db)?;
        if rows.is_empty() {
            return Err(Error::Database(format!("table {} not found", table(doctype))));
        }
        let cols: Columns = rows.iter().map(|r| (r.get(0), r.get(1))).collect();
        self.columns.insert(doctype.to_string(), cols.clone());
        self.fresh.insert(doctype.to_string());
        Ok(cols)
    }

    /// Kolom untuk `insert`/`update`. Dibaca ulang sekali per peminjaman koneksi: dengan cache lama, nilai kolom
    /// yang baru ditambahkan proses lain (custom field, `bench migrate`) akan dibuang tanpa error.
    fn columns_for_write(&mut self, doctype: &str) -> Result<Columns> {
        if !self.fresh.contains(doctype) {
            self.columns.remove(doctype);
        }
        self.columns(doctype)
    }

    fn run(&mut self, sql: &str, params: &[Option<String>]) -> std::result::Result<u64, postgres::Error> {
        let refs: Vec<&(dyn ToSql + Sync)> = params.iter().map(|p| p as &(dyn ToSql + Sync)).collect();
        self.client.execute(sql, &refs)
    }

    /// Pasangan `(kolom, udt)` dan nilai teks untuk kunci `row` yang memang kolom tabel.
    fn values(cols: &[(String, String)], row: &Row) -> (Vec<(String, String)>, Vec<Option<String>>) {
        cols.iter()
            .filter_map(|(c, udt)| {
                row.get(c).map(|v| {
                    // Seperti `get_valid_dict` Frappe (`flt`/`cint`): kolom angka tidak menerima NULL.
                    let numeric = matches!(udt.as_str(), "numeric" | "int2" | "int4" | "int8");
                    let text = if v.is_null() && numeric && c != "name" {
                        Some("0".to_string())
                    } else {
                        to_text(v, udt)
                    };
                    ((c.clone(), udt.clone()), text)
                })
            })
            .unzip()
    }
}

/// Batas waktu bawaan menunggu koneksi bebas saat pool penuh.
pub const CHECKOUT_TIMEOUT: Duration = Duration::from_secs(30);
/// Koneksi yang menganggur lebih lama dari ini ditutup saat diambil, bukan dipakai ulang.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(300);
/// Umur cache kolom sebuah koneksi pool. Setelah itu cache dikosongkan saat koneksi diambil, jadi kolom baru dari
/// `bench migrate` atau custom field terlihat paling lambat sebesar ini. Tanpa batas ini setiap permintaan membaca
/// `information_schema` ulang untuk tiap DocType (profil bench 25 Des: 2.778 query, 70% waktu SQL Rust).
pub const COLUMNS_TTL: Duration = Duration::from_secs(10);

#[derive(Default)]
struct PoolState {
    open: usize,
    idle: Vec<(PgStore, Instant)>,
}

/// Pool koneksi PostgreSQL untuk satu site (FRM-03-001). Frappe membuka koneksi baru setiap permintaan; Rust memakai
/// ulang koneksi yang sudah disiapkan [`PgStore::connect_site`] (`search_path`, `REPEATABLE READ`).
///
/// - Paling banyak `max_open` koneksi terbuka. Bila penuh, [`PgPool::get`] menunggu sampai [`CHECKOUT_TIMEOUT`].
/// - Saat dikembalikan, transaksi yang tertinggal (error atau panik di tengah) di-`rollback`. Koneksi yang putus
///   atau menganggur lebih dari [`IDLE_TIMEOUT`] dibuang.
/// - Cache kolom tiap koneksi dikosongkan bila sudah lebih tua dari [`COLUMNS_TTL`] saat koneksi diambil.
pub struct PgPool {
    site: DbConfig,
    max_open: usize,
    idle_timeout: Duration,
    checkout_timeout: Duration,
    state: Mutex<PoolState>,
    freed: Condvar,
}

impl std::fmt::Debug for PgPool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PgPool")
            .field("site", &self.site)
            .field("max_open", &self.max_open)
            .field("open", &self.open_connections())
            .field("idle", &self.idle_connections())
            .finish_non_exhaustive()
    }
}

impl PgPool {
    /// Pool untuk `site` dengan paling banyak `max_open` koneksi (minimal 1).
    pub fn new(site: DbConfig, max_open: usize) -> PgPool {
        PgPool {
            site,
            max_open: max_open.max(1),
            idle_timeout: IDLE_TIMEOUT,
            checkout_timeout: CHECKOUT_TIMEOUT,
            state: Mutex::default(),
            freed: Condvar::new(),
        }
    }

    /// Ganti [`IDLE_TIMEOUT`].
    pub fn idle_timeout(mut self, timeout: Duration) -> PgPool {
        self.idle_timeout = timeout;
        self
    }

    /// Ganti [`CHECKOUT_TIMEOUT`].
    pub fn checkout_timeout(mut self, timeout: Duration) -> PgPool {
        self.checkout_timeout = timeout;
        self
    }

    fn lock(&self) -> MutexGuard<'_, PoolState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Jumlah koneksi terbuka (dipakai dan menganggur).
    pub fn open_connections(&self) -> usize {
        self.lock().open
    }

    /// Jumlah koneksi menganggur di pool.
    pub fn idle_connections(&self) -> usize {
        self.lock().idle.len()
    }

    /// Koneksi untuk satu permintaan; kembali ke pool saat [`PooledStore`] di-drop.
    pub fn get(self: &Arc<Self>) -> Result<PooledStore> {
        let deadline = Instant::now() + self.checkout_timeout;
        let mut stale = Vec::new();
        let mut state = self.lock();
        loop {
            if let Some((mut store, since)) = state.idle.pop() {
                if since.elapsed() >= self.idle_timeout || store.client.is_closed() {
                    state.open -= 1;
                    stale.push(store);
                    continue;
                }
                drop(state);
                if store.columns_since.elapsed() >= COLUMNS_TTL {
                    store.columns.clear();
                    store.columns_since = Instant::now();
                }
                store.fresh.clear();
                store.rows.clear();
                store.in_txn = false;
                return Ok(self.lend(store));
            }
            if state.open < self.max_open {
                state.open += 1;
                drop(state);
                drop(stale);
                return match PgStore::connect_site(&self.site) {
                    Ok(store) => Ok(self.lend(store)),
                    Err(e) => {
                        self.lock().open -= 1;
                        self.freed.notify_one();
                        Err(e)
                    }
                };
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(Error::Database(format!(
                    "pool koneksi penuh: {} koneksi terpakai",
                    self.max_open
                )));
            }
            state = self
                .freed
                .wait_timeout(state, deadline - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    fn lend(self: &Arc<Self>, store: PgStore) -> PooledStore {
        PooledStore {
            store: Some(store),
            pool: Arc::clone(self),
        }
    }
}

/// Koneksi pinjaman dari [`PgPool`]; memenuhi [`Store`].
pub struct PooledStore {
    store: Option<PgStore>,
    pool: Arc<PgPool>,
}

impl std::fmt::Debug for PooledStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PooledStore").finish_non_exhaustive()
    }
}

impl PooledStore {
    fn conn(&mut self) -> Result<&mut PgStore> {
        self.store
            .as_mut()
            .ok_or_else(|| Error::Database("koneksi sudah dikembalikan ke pool".into()))
    }

    /// Jalankan SQL mentah ([`PgStore::execute`]).
    pub fn execute(&mut self, sql: &str) -> Result<()> {
        self.conn()?.execute(sql)
    }
}

impl Drop for PooledStore {
    fn drop(&mut self) {
        let Some(mut store) = self.store.take() else {
            return;
        };
        let healthy = !store.client.is_closed() && store.client.batch_execute("rollback").is_ok();
        let mut state = self.pool.lock();
        if healthy {
            state.idle.push((store, Instant::now()));
        } else {
            state.open -= 1;
        }
        drop(state);
        self.pool.freed.notify_one();
    }
}

impl Store for PooledStore {
    fn password_hash(&mut self, doctype: &str, name: &str, fieldname: &str) -> Result<Option<String>> {
        self.conn()?.password_hash(doctype, name, fieldname)
    }
    fn set_password_hash(&mut self, doctype: &str, name: &str, fieldname: &str, value: &str) -> Result<()> {
        self.conn()?.set_password_hash(doctype, name, fieldname, value)
    }
    fn session_insert(&mut self, row: SessionRow) -> Result<()> {
        self.conn()?.session_insert(row)
    }
    fn session_get(&mut self, sid: &str) -> Result<Option<SessionRow>> {
        self.conn()?.session_get(sid)
    }
    fn session_update(&mut self, sid: &str, data: &str, lastupdate: &str) -> Result<()> {
        self.conn()?.session_update(sid, data, lastupdate)
    }
    fn session_delete(&mut self, sid: &str) -> Result<()> {
        self.conn()?.session_delete(sid)
    }
    fn session_list(&mut self, user: &str) -> Result<Vec<(String, String)>> {
        self.conn()?.session_list(user)
    }
    fn rename(&mut self, doctype: &str, old: &str, new: &str) -> Result<()> {
        self.conn()?.rename(doctype, old, new)
    }
    fn sync_doctype(&mut self, dt: &frappe_meta::DocType) -> Result<()> {
        self.conn()?.sync_doctype(dt)
    }
    fn begin(&mut self) -> Result<()> {
        self.conn()?.begin()
    }
    fn commit(&mut self) -> Result<()> {
        self.conn()?.commit()
    }
    fn rollback(&mut self) -> Result<()> {
        self.conn()?.rollback()
    }
    fn find(&mut self, doctype: &str, filters: Filters<'_>) -> Result<Vec<Row>> {
        self.conn()?.find(doctype, filters)
    }
    fn query(&mut self, doctype: &str, query: &StoreQuery) -> Result<Vec<Row>> {
        self.conn()?.query(doctype, query)
    }
    fn find_for_update(&mut self, doctype: &str, filters: Filters<'_>) -> Result<Vec<Row>> {
        self.conn()?.find_for_update(doctype, filters)
    }
    fn insert(&mut self, doctype: &str, row: Row) -> Result<()> {
        self.conn()?.insert(doctype, row)
    }
    fn update(&mut self, doctype: &str, row: Row) -> Result<()> {
        self.conn()?.update(doctype, row)
    }
    fn delete(&mut self, doctype: &str, filters: Filters<'_>) -> Result<usize> {
        self.conn()?.delete(doctype, filters)
    }
    fn next_series(&mut self, key: &str) -> Result<u64> {
        self.conn()?.next_series(key)
    }
    fn next_sequence(&mut self, doctype: &str) -> Result<u64> {
        self.conn()?.next_sequence(doctype)
    }
    fn singles(&mut self, doctype: &str) -> Result<Row> {
        self.conn()?.singles(doctype)
    }
    fn set_singles(&mut self, doctype: &str, values: &Row, replace: bool) -> Result<()> {
        self.conn()?.set_singles(doctype, values, replace)
    }
    fn encrypted_password(&mut self, doctype: &str, name: &str, fieldname: &str) -> Result<Option<String>> {
        self.conn()?.encrypted_password(doctype, name, fieldname)
    }
    fn set_encrypted_password(
        &mut self,
        doctype: &str,
        name: &str,
        fieldname: &str,
        value: &str,
    ) -> Result<()> {
        self.conn()?
            .set_encrypted_password(doctype, name, fieldname, value)
    }
}

/// Jumlah pernyataan DDL (atau tabel yang dihapus) per transaksi pada skema sementara.
const DDL_CHUNK: usize = 25;

impl Drop for PgStore {
    fn drop(&mut self) {
        if let Some(schema) = self.temp_schema.take() {
            // `rollback` agar transaksi yang gagal di tengah tes tidak menghalangi `drop schema`.
            let _ = self.client.batch_execute("rollback");
            // Tabel dihapus bertahap dengan alasan yang sama seperti saat dibuat.
            let tables: Vec<String> = self
                .client
                .query(
                    "select tablename::text from pg_tables where schemaname = $1::text",
                    &[&schema],
                )
                .map(|rows| rows.iter().map(|r| r.get(0)).collect())
                .unwrap_or_default();
            for chunk in tables.chunks(DDL_CHUNK) {
                let names: Vec<String> = chunk
                    .iter()
                    .map(|t| format!("{}.{}", quote(&schema), quote(t)))
                    .collect();
                let _ = self
                    .client
                    .batch_execute(&format!("drop table if exists {} cascade", names.join(", ")));
            }
            let _ = self
                .client
                .batch_execute(&format!("drop schema if exists {} cascade", quote(&schema)));
        }
    }
}

impl Store for PgStore {
    fn password_hash(&mut self, doctype: &str, name: &str, fieldname: &str) -> Result<Option<String>> {
        let rows = self
            .client
            .query(
                "select password::text from \"__Auth\" where doctype = $1::text and name = $2::text \
                 and fieldname = $3::text and encrypted = 0 limit 1",
                &[&doctype, &name, &fieldname],
            )
            .map_err(db)?;
        Ok(rows.first().and_then(|r| r.get::<_, Option<String>>(0)))
    }

    fn set_password_hash(&mut self, doctype: &str, name: &str, fieldname: &str, value: &str) -> Result<()> {
        self.client
            .execute(
                "insert into \"__Auth\" (doctype, name, fieldname, password, encrypted) \
                 values ($1::text, $2::text, $3::text, $4::text, 0) \
                 on conflict (doctype, name, fieldname) do update set password = excluded.password, encrypted = 0",
                &[&doctype, &name, &fieldname, &value],
            )
            .map_err(db)?;
        Ok(())
    }

    fn session_insert(&mut self, row: SessionRow) -> Result<()> {
        self.client
            .execute(
                "insert into \"tabSessions\" (\"user\", sid, sessiondata, lastupdate, status) \
                 values ($1::text, $2::text, $3::text, $4::text::timestamp, 'Active')",
                &[&row.user, &row.sid, &row.data, &row.lastupdate],
            )
            .map_err(db)?;
        Ok(())
    }

    fn session_get(&mut self, sid: &str) -> Result<Option<SessionRow>> {
        let rows = self
            .client
            .query(
                "select \"user\"::text, sessiondata::text, lastupdate::text from \"tabSessions\" \
                 where sid = $1::text limit 1",
                &[&sid],
            )
            .map_err(db)?;
        let text = |r: &postgres::Row, i: usize| r.get::<_, Option<String>>(i).unwrap_or_default();
        Ok(rows.first().map(|r| SessionRow {
            sid: sid.to_string(),
            user: text(r, 0),
            data: text(r, 1),
            lastupdate: text(r, 2),
        }))
    }

    fn session_update(&mut self, sid: &str, data: &str, lastupdate: &str) -> Result<()> {
        self.client
            .execute(
                "update \"tabSessions\" set sessiondata = $1::text, lastupdate = $2::text::timestamp \
                 where sid = $3::text",
                &[&data, &lastupdate, &sid],
            )
            .map_err(db)?;
        Ok(())
    }

    fn session_delete(&mut self, sid: &str) -> Result<()> {
        self.client
            .execute("delete from \"tabSessions\" where sid = $1::text", &[&sid])
            .map_err(db)?;
        Ok(())
    }

    fn session_list(&mut self, user: &str) -> Result<Vec<(String, String)>> {
        let rows = self
            .client
            .query(
                "select sid::text, lastupdate::text from \"tabSessions\" where \"user\" = $1::text",
                &[&user],
            )
            .map_err(db)?;
        Ok(rows
            .iter()
            .map(|r| {
                let text = |i: usize| r.get::<_, Option<String>>(i).unwrap_or_default();
                (text(0), text(1))
            })
            .collect())
    }

    fn rename(&mut self, doctype: &str, old: &str, new: &str) -> Result<()> {
        self.forget(doctype);
        let sql = format!(
            "update {} set \"name\" = $1::text where \"name\" = $2::text",
            table(doctype)
        );
        match self.client.execute(&sql, &[&new, &old]) {
            Ok(0) => Err(Error::not_found(doctype, old)),
            Ok(_) => Ok(()),
            Err(e) if e.code() == Some(&SqlState::UNIQUE_VIOLATION) => Err(Error::Duplicate {
                doctype: doctype.into(),
                name: new.into(),
            }),
            Err(e) => Err(db(e)),
        }
    }

    fn sync_doctype(&mut self, dt: &frappe_meta::DocType) -> Result<()> {
        self.rows.clear();
        self.sync_table(dt).map(drop)
    }

    fn begin(&mut self) -> Result<()> {
        self.rows.clear();
        self.in_txn = true;
        self.client.batch_execute("begin").map_err(db)
    }

    fn commit(&mut self) -> Result<()> {
        self.rows.clear();
        self.in_txn = false;
        self.client.batch_execute("commit").map_err(db)
    }

    fn rollback(&mut self) -> Result<()> {
        self.rows.clear();
        self.in_txn = false;
        self.client.batch_execute("rollback").map_err(db)
    }

    /// Di dalam transaksi, `find` dengan satu filter `name` dibaca sekali per dokumen: isolasi `REPEATABLE READ`
    /// membuat hasilnya sama sampai transaksi sendiri menulis DocType itu.
    fn find(&mut self, doctype: &str, filters: Filters<'_>) -> Result<Vec<Row>> {
        let key = match filters {
            [("name", Value::String(name))] if self.in_txn => Some((doctype.to_string(), name.clone())),
            _ => None,
        };
        if let Some(found) = key.as_ref().and_then(|k| self.rows.get(k)) {
            return Ok(found.clone());
        }
        let found = self.select(doctype, filters, "")?;
        if let Some(key) = key {
            self.rows.insert(key, found.clone());
        }
        Ok(found)
    }

    fn find_for_update(&mut self, doctype: &str, filters: Filters<'_>) -> Result<Vec<Row>> {
        self.select(doctype, filters, " for update")
    }

    fn query(&mut self, doctype: &str, query: &StoreQuery) -> Result<Vec<Row>> {
        let cols = self.columns(doctype)?;
        let mut params = Vec::new();
        let conditions: Vec<String> = query
            .conditions
            .iter()
            .map(|c| condition_sql(&cols, c, &mut params))
            .collect();
        let mut parts = conditions;
        if !query.or_conditions.is_empty() {
            let any: Vec<String> = query
                .or_conditions
                .iter()
                .map(|c| condition_sql(&cols, c, &mut params))
                .collect();
            parts.push(format!("({})", any.join(" or ")));
        }
        let filter = if parts.is_empty() {
            String::new()
        } else {
            format!(" where {}", parts.join(" and "))
        };
        // `distinct on` mengharuskan kuncinya menjadi awal `order by`.
        let keys: Vec<String> = query
            .distinct_on
            .iter()
            .filter(|k| cols.iter().any(|(c, _)| c == *k))
            .map(|k| format!("{}.{}", table(doctype), quote(k)))
            .collect();
        let sorted = query
            .order
            .iter()
            .filter(|o| cols.iter().any(|(c, _)| *c == o.column))
            // Dengan nama tabel: `order by "qty"` saja akan memakai kolom hasil `"qty"::text` (urutan teks).
            .map(|o| {
                let dir = if o.desc { "desc" } else { "asc" };
                format!("{}.{} {dir}", table(doctype), quote(&o.column))
            });
        let order: Vec<String> = keys.iter().cloned().chain(sorted).collect();
        let order = if query.find_order && query.order.is_empty() && keys.is_empty() {
            FIND_ORDER.to_string()
        } else if order.is_empty() {
            String::new()
        } else {
            format!(" order by {}", order.join(", "))
        };
        let mut page = String::new();
        if let Some(limit) = query.limit {
            page.push_str(&format!(" limit {limit}"));
        }
        if query.offset > 0 {
            page.push_str(&format!(" offset {}", query.offset));
        }
        page.push_str(match query.lock {
            None => "",
            Some(RowLock::Wait) => " for update",
            Some(RowLock::NoWait) => " for update nowait",
            Some(RowLock::SkipLocked) => " for update skip locked",
        });
        let distinct = if keys.is_empty() {
            String::new()
        } else {
            format!("distinct on ({}) ", keys.join(", "))
        };
        let cols: Vec<&(String, String)> = cols.iter().filter(|(c, _)| query.reads(c)).collect();
        let select: Vec<String> = cols.iter().map(|(c, _)| format!("{}::text", quote(c))).collect();
        let sql = format!(
            "select {distinct}{} from {}{filter}{order}{page}",
            select.join(", "),
            table(doctype)
        );
        let refs: Vec<&(dyn ToSql + Sync)> = params.iter().map(|p| p as &(dyn ToSql + Sync)).collect();
        let rows = self.client.query(&sql, &refs).map_err(db)?;
        Ok(rows
            .iter()
            .map(|r| {
                cols.iter()
                    .enumerate()
                    .map(|(i, (c, udt))| (c.clone(), column_value(c, r.get(i), udt)))
                    .collect()
            })
            .collect())
    }

    fn insert(&mut self, doctype: &str, row: Row) -> Result<()> {
        self.forget(doctype);
        let cols = self.columns_for_write(doctype)?;
        let (names, params) = Self::values(&cols, &row);
        let sql = format!(
            "insert into {} ({}) values ({})",
            table(doctype),
            names.iter().map(|(c, _)| quote(c)).collect::<Vec<_>>().join(", "),
            names
                .iter()
                .enumerate()
                .map(|(i, (_, udt))| param(i + 1, udt))
                .collect::<Vec<_>>()
                .join(", ")
        );
        match self.run(&sql, &params) {
            Err(e) if e.code() == Some(&SqlState::UNIQUE_VIOLATION) => Err(Error::Duplicate {
                doctype: doctype.into(),
                name: row.get("name").and_then(Value::as_str).unwrap_or_default().into(),
            }),
            other => other.map(drop).map_err(db),
        }
    }

    fn update(&mut self, doctype: &str, row: Row) -> Result<()> {
        let name = match row.get("name") {
            Some(Value::String(s)) if !s.is_empty() => s.clone(),
            _ => return Err(Error::validation(format!("{doctype}: row without name"))),
        };
        self.forget(doctype);
        let cols = self.columns_for_write(doctype)?;
        let (names, mut params): (Vec<_>, Vec<_>) = {
            let (n, p) = Self::values(&cols, &row);
            n.into_iter().zip(p).filter(|((c, _), _)| c != "name").unzip()
        };
        let mut set: Vec<String> = names
            .iter()
            .enumerate()
            .map(|(i, (c, udt))| format!("{} = {}", quote(c), param(i + 1, udt)))
            .collect();
        if set.is_empty() {
            set.push("name = name".into()); // tetap memeriksa bahwa baris ada
        }
        params.push(Some(name.clone()));
        // Kolom `name` bisa bigint (`autoincrement`), jadi parameternya di-cast ke tipe kolom.
        let name_type = cols
            .iter()
            .find(|(c, _)| c == "name")
            .map_or("varchar", |(_, udt)| udt.as_str());
        let sql = format!(
            "update {} set {} where name = {}",
            table(doctype),
            set.join(", "),
            param(params.len(), name_type)
        );
        match self.run(&sql, &params).map_err(db)? {
            0 => Err(Error::not_found(doctype, name)),
            _ => Ok(()),
        }
    }

    fn delete(&mut self, doctype: &str, filters: Filters<'_>) -> Result<usize> {
        self.forget(doctype);
        let cols = self.columns(doctype)?;
        let mut params = Vec::new();
        let filter = where_clause(&cols, filters, &mut params);
        let n = self
            .run(&format!("delete from {}{filter}", table(doctype)), &params)
            .map_err(db)?;
        Ok(usize::try_from(n).unwrap_or(usize::MAX))
    }

    fn next_series(&mut self, key: &str) -> Result<u64> {
        let row = self
            .client
            .query_one(
                "insert into \"tabSeries\" (name, current) values ($1::text, 1) on conflict (name) \
                 do update set current = coalesce(\"tabSeries\".current, 0) + 1 returning current::int8",
                &[&key],
            )
            .map_err(db)?;
        u64::try_from(row.get::<_, i64>(0)).map_err(|e| Error::Database(e.to_string()))
    }

    fn next_sequence(&mut self, doctype: &str) -> Result<u64> {
        let sequence = format!(
            "\"{}\"",
            crate::store::sequence_name(doctype).replace('"', "\"\"")
        );
        let row = self
            .client
            .query_one("select nextval($1::text::regclass)::int8", &[&sequence])
            .map_err(db)?;
        u64::try_from(row.get::<_, i64>(0)).map_err(|e| Error::Database(e.to_string()))
    }

    fn singles(&mut self, doctype: &str) -> Result<Row> {
        let rows = self
            .client
            .query(
                "select field::text, value::text from \"tabSingles\" where doctype = $1::text",
                &[&doctype],
            )
            .map_err(db)?;
        Ok(rows
            .iter()
            .filter_map(|r| {
                let field: Option<String> = r.get(0);
                let value: Option<String> = r.get(1);
                field.map(|f| (f, value.map_or(Value::Null, Value::String)))
            })
            .collect())
    }

    fn set_singles(&mut self, doctype: &str, values: &Row, replace: bool) -> Result<()> {
        if replace {
            self.client
                .execute("delete from \"tabSingles\" where doctype = $1::text", &[&doctype])
                .map_err(db)?;
        }
        for (field, v) in values {
            let value = single_text(v);
            let params: [&(dyn ToSql + Sync); 3] = [&doctype, field, &value];
            if !replace {
                self.client
                    .execute(
                        "delete from \"tabSingles\" where doctype = $1::text and field = $2::text",
                        &params[..2],
                    )
                    .map_err(db)?;
            }
            self.client
                .execute(
                    "insert into \"tabSingles\" (doctype, field, value) values ($1::text, $2::text, $3::text)",
                    &params,
                )
                .map_err(db)?;
        }
        Ok(())
    }

    fn encrypted_password(&mut self, doctype: &str, name: &str, fieldname: &str) -> Result<Option<String>> {
        let rows = self
            .client
            .query(
                "select password::text from \"__Auth\" where doctype = $1::text and name = $2::text \
                 and fieldname = $3::text and encrypted = 1 limit 1",
                &[&doctype, &name, &fieldname],
            )
            .map_err(db)?;
        Ok(rows.first().and_then(|r| r.get::<_, Option<String>>(0)))
    }

    fn set_encrypted_password(
        &mut self,
        doctype: &str,
        name: &str,
        fieldname: &str,
        value: &str,
    ) -> Result<()> {
        self.client
            .execute(
                "insert into \"__Auth\" (doctype, name, fieldname, password, encrypted) \
                 values ($1::text, $2::text, $3::text, $4::text, 1) \
                 on conflict (doctype, name, fieldname) do update set password = excluded.password, encrypted = 1",
                &[&doctype, &name, &fieldname, &value],
            )
            .map_err(db)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use frappe_meta::serde_json::json;

    use super::*;

    #[test]
    fn values_round_trip_in_to_row_format() {
        assert_eq!(from_text(Some("12.500000000".into()), "numeric"), json!("12.5"));
        assert_eq!(from_text(Some("0.000000000".into()), "numeric"), json!("0"));
        assert_eq!(
            from_text(Some("2026-12-21 08:00:00".into()), "timestamp"),
            json!("2026-12-21 08:00:00.000000")
        );
        assert_eq!(from_text(Some("1".into()), "int2"), json!(1));
        assert_eq!(from_text(None, "varchar"), Value::Null);
        assert_eq!(to_text(&json!(""), "date"), None);
        assert_eq!(to_text(&json!(""), "varchar").as_deref(), Some(""));
        assert_eq!(to_text(&json!(true), "int2").as_deref(), Some("1"));
    }

    #[test]
    fn where_clause_treats_missing_columns_as_null() {
        let cols = [("name".to_string(), "varchar".to_string())];
        let mut params = Vec::new();
        let sql = where_clause(&cols, &[("name", json!("A")), ("x", Value::Null)], &mut params);
        assert_eq!(sql, " where \"name\" = $1::text::varchar");
        assert_eq!(params, [Some("A".to_string())]);
        assert_eq!(
            where_clause(&cols, &[("x", json!(1))], &mut params),
            " where false"
        );
    }
}
