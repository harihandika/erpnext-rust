//! Site config (`frappe.conf`). Port dari `frappe/config.py` (`get_site_config`).
//!
//! Isinya `sites/common_site_config.json` yang ditimpa `sites/<site>/site_config.json`. Override dari variabel
//! lingkungan (`FRAPPE_REDIS_*`, `_apply_common_env_overrides`) belum diport karena Redis belum dipakai.

use std::path::Path;

use frappe_meta::serde_json::{self, Value};

use crate::store::Row;
use crate::{Error, Result};

/// Site config yang sudah digabung.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SiteConfig {
    /// Kunci -> nilai JSON.
    pub values: Row,
}

impl SiteConfig {
    /// `get_site_config(sites_path, site_path)`: `common_site_config.json` (boleh tidak ada), lalu
    /// `<site>/site_config.json` (wajib ada). File yang bukan JSON object menghasilkan error.
    pub fn load(sites_dir: &Path, site: &str) -> Result<SiteConfig> {
        let common = sites_dir.join("common_site_config.json");
        let mut values = if common.exists() {
            read(&common)?
        } else {
            Row::new()
        };
        let site_config = sites_dir.join(site).join("site_config.json");
        if !site_config.exists() {
            return Err(Error::validation_kind(
                "IncorrectSitePath",
                format!("{site} does not exist."),
            ));
        }
        values.extend(read(&site_config)?);
        Ok(SiteConfig { values })
    }

    /// `frappe.conf.get(key)`.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.values.get(key)
    }

    /// `if frappe.conf.<key>:` dengan aturan truthiness Python ([`truthy`]).
    pub fn is_set(&self, key: &str) -> bool {
        self.get(key).is_some_and(truthy)
    }

    /// `cint(frappe.conf.<key>)`.
    pub fn int(&self, key: &str) -> i64 {
        crate::num::cint(self.get(key).unwrap_or(&Value::Null), 0)
    }
}

/// Truthiness Python untuk nilai JSON: `null`, `false`, `0`, `""`, `[]`, dan `{}` bernilai salah. String `"0"`
/// bernilai benar, sama seperti di Python.
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// Koneksi database site (`get_site_config`, bagian `db_*`). Variabel lingkungan `FRAPPE_DB_*` menimpa site config,
/// sama seperti Python.
#[derive(Clone, PartialEq, Eq)]
pub struct DbConfig {
    /// `db_type`: `mariadb` (bawaan Frappe) atau `postgres`.
    pub db_type: String,
    /// `db_host`, bawaan `127.0.0.1`.
    pub host: String,
    /// `db_port`, bawaan 3306 (MariaDB) atau 5432 (PostgreSQL).
    pub port: u16,
    /// `db_socket`. Untuk PostgreSQL hanya dipakai bila `host` kosong (`self.host or self.socket`).
    pub socket: Option<String>,
    /// `db_user`, bawaan `db_name`.
    pub user: String,
    /// `db_password`.
    pub password: Option<String>,
    /// `db_name`, bawaan `db_user`.
    pub name: String,
    /// `db_schema` (PostgreSQL), bawaan `public`.
    pub schema: String,
}

impl std::fmt::Debug for DbConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DbConfig")
            .field("db_type", &self.db_type)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("socket", &self.socket)
            .field("user", &self.user)
            .field("password", &self.password.as_ref().map(|_| "***"))
            .field("name", &self.name)
            .field("schema", &self.schema)
            .finish()
    }
}

/// Nilai config sebagai teks; kosong dianggap tidak ada (`or` di Python).
fn config_text(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

impl DbConfig {
    /// Dari site config dan variabel lingkungan proses.
    pub fn from_conf(conf: &SiteConfig) -> Result<DbConfig> {
        DbConfig::from_conf_with(conf, |key| std::env::var(key).ok())
    }

    /// Dari site config dengan sumber variabel lingkungan `env` (untuk tes).
    pub fn from_conf_with(conf: &SiteConfig, env: impl Fn(&str) -> Option<String>) -> Result<DbConfig> {
        let get = |env_key: &str, key: &str| {
            env(env_key)
                .filter(|v| !v.is_empty())
                .or_else(|| config_text(conf.get(key)))
        };
        let db_type = get("FRAPPE_DB_TYPE", "db_type").unwrap_or_else(|| "mariadb".into());
        let port = match get("FRAPPE_DB_PORT", "db_port") {
            Some(port) => port
                .trim()
                .parse()
                .map_err(|_| Error::validation(format!("db_port tidak valid: {port}")))?,
            None if db_type == "postgres" => 5432,
            None => 3306,
        };
        let user = get("FRAPPE_DB_USER", "db_user").or_else(|| config_text(conf.get("db_name")));
        let name = get("FRAPPE_DB_NAME", "db_name").or_else(|| user.clone());
        let name =
            name.ok_or_else(|| Error::validation("site must be fully initialized, db_name missing"))?;
        let schema = config_text(conf.get("db_schema")).unwrap_or_else(|| "public".into());
        Ok(DbConfig {
            host: get("FRAPPE_DB_HOST", "db_host").unwrap_or_else(|| "127.0.0.1".into()),
            port,
            socket: get("FRAPPE_DB_SOCKET", "db_socket"),
            user: user.unwrap_or_else(|| name.clone()),
            password: get("FRAPPE_DB_PASSWORD", "db_password"),
            name,
            schema: schema.replace(['\'', '"'], ""),
            db_type,
        })
    }
}

fn read(path: &Path) -> Result<Row> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| Error::validation(format!("{} tidak bisa dibaca: {e}", path.display())))?;
    match serde_json::from_str::<Value>(&text)? {
        Value::Object(values) => Ok(values),
        _ => Err(Error::validation(format!("{} is invalid", path.display()))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use frappe_meta::serde_json::json;

    #[test]
    fn truthiness_like_python() {
        for v in [
            json!(null),
            json!(false),
            json!(0),
            json!(0.0),
            json!(""),
            json!([]),
            json!({}),
        ] {
            assert!(!truthy(&v), "{v}");
        }
        for v in [
            json!(true),
            json!(1),
            json!(-1),
            json!("0"),
            json!([0]),
            json!({"a": 0}),
        ] {
            assert!(truthy(&v), "{v}");
        }
    }

    fn conf(v: Value) -> SiteConfig {
        SiteConfig {
            values: v.as_object().cloned().unwrap_or_default(),
        }
    }

    #[test]
    fn db_config_like_get_site_config() -> Result<()> {
        let no_env = |_: &str| None;
        let db = DbConfig::from_conf_with(
            &conf(json!({"db_type": "postgres", "db_name": "_1a2b", "db_password": "rahasia"})),
            no_env,
        )?;
        assert_eq!(
            (db.host.as_str(), db.port, db.user.as_str()),
            ("127.0.0.1", 5432, "_1a2b")
        );
        assert_eq!((db.name.as_str(), db.schema.as_str()), ("_1a2b", "public"));
        assert!(
            !format!("{db:?}").contains("rahasia"),
            "password tidak ikut Debug"
        );

        let db = DbConfig::from_conf_with(&conf(json!({"db_user": "u", "db_port": "3307"})), no_env)?;
        assert_eq!(
            (db.db_type.as_str(), db.port, db.name.as_str()),
            ("mariadb", 3307, "u")
        );

        let env = |key: &str| match key {
            "FRAPPE_DB_HOST" => Some("db.internal".to_string()),
            "FRAPPE_DB_PORT" => Some("6432".to_string()),
            "FRAPPE_DB_USER" => Some(String::new()),
            _ => None,
        };
        let site = conf(
            json!({"db_type": "postgres", "db_name": "erp", "db_user": "erp_user",
            "db_host": "localhost", "db_port": 5433, "db_schema": "\"tenant\""}),
        );
        let db = DbConfig::from_conf_with(&site, env)?;
        assert_eq!((db.host.as_str(), db.port), ("db.internal", 6432));
        assert_eq!(
            (db.user.as_str(), db.schema.as_str()),
            ("erp_user", "tenant"),
            "env kosong diabaikan"
        );

        let missing = DbConfig::from_conf_with(&conf(json!({})), no_env);
        assert!(missing.is_err(), "tanpa db_name");
        Ok(())
    }

    #[test]
    fn site_config_overrides_common_config() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("frappe_conf_{}", std::process::id()));
        let site = dir.join("erp.local");
        std::fs::create_dir_all(&site).map_err(|e| Error::validation(e.to_string()))?;
        let write = |path: std::path::PathBuf, text: &str| {
            std::fs::write(path, text).map_err(|e| Error::validation(e.to_string()))
        };
        write(
            dir.join("common_site_config.json"),
            r#"{"pause_scheduler": 1, "scheduler_interval": 300}"#,
        )?;
        write(site.join("site_config.json"), r#"{"pause_scheduler": 0}"#)?;
        let conf = SiteConfig::load(&dir, "erp.local");
        let missing = SiteConfig::load(&dir, "other.local");
        std::fs::remove_dir_all(&dir).map_err(|e| Error::validation(e.to_string()))?;
        let conf = conf?;
        assert!(!conf.is_set("pause_scheduler"));
        assert_eq!(conf.int("scheduler_interval"), 300);
        assert!(!conf.is_set("maintenance_mode"));
        let missing = missing.err().map(|e| e.to_string()).unwrap_or_default();
        assert_eq!(missing, "other.local does not exist.");
        Ok(())
    }
}
