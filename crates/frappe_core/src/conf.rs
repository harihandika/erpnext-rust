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
