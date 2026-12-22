//! Skema tabel `tab<DocType>` yang kompatibel dengan Frappe (FRM-03-002, bagian DDL).
//!
//! Port dari `frappe/database/{mariadb,postgres}/schema.py`, `type_map` di `database.py` masing-masing, dan
//! `frappe/database/schema.py::get_definition`.
//! Dengan database bersama (ADR-001) tabel dibuat oleh `bench migrate`; fungsi ini dipakai untuk database uji
//! dan untuk memeriksa bahwa skema hasil Rust sama dengan skema Frappe.

use frappe_meta::{DocField, DocType, FieldType};

/// `VARCHAR_LEN` Frappe.
pub const VARCHAR_LEN: i64 = 140;
/// Kolom standar setiap tabel (`DEFAULT_COLUMNS`).
pub const DEFAULT_COLUMNS: &[&str] = &[
    "name",
    "creation",
    "modified",
    "modified_by",
    "owner",
    "docstatus",
    "idx",
];
/// Kolom tambahan child table (`CHILD_TABLE_COLUMNS`).
pub const CHILD_TABLE_COLUMNS: &[&str] = &["parent", "parenttype", "parentfield"];
/// Kolom opsional tabel induk (`OPTIONAL_COLUMNS`).
pub const OPTIONAL_COLUMNS: &[&str] = &["_user_tags", "_comments", "_assign", "_liked_by"];

/// Database tujuan DDL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    /// MariaDB/MySQL (`frappe/database/mariadb`).
    MariaDb,
    /// PostgreSQL (`frappe/database/postgres`).
    Postgres,
}

/// `(tipe, ukuran)` dari `type_map` dialek; `None` untuk field tanpa kolom.
fn type_map(ft: &FieldType, dialect: Dialect) -> Option<(&'static str, &'static str)> {
    use FieldType as F;
    let pg = dialect == Dialect::Postgres;
    let long_text = if pg { "text" } else { "longtext" };
    Some(match ft {
        F::Currency | F::Float | F::Percent | F::Duration => ("decimal", "21,9"),
        F::Int => ("int", if pg { "" } else { "11" }),
        F::LongInt => ("bigint", if pg { "" } else { "20" }),
        F::Check if pg => ("smallint", ""),
        F::Check => ("tinyint", "4"),
        F::Rating => ("decimal", "3,2"),
        F::SmallText | F::Text | F::Password | F::Attach | F::AttachImage => ("text", ""),
        F::LongText | F::Code | F::TextEditor | F::MarkdownEditor | F::HtmlEditor => (long_text, ""),
        F::Signature | F::Barcode | F::Geolocation => (long_text, ""),
        F::Date => ("date", ""),
        F::Datetime if pg => ("timestamp", ""),
        F::Datetime => ("datetime", "6"),
        F::Time => ("time", "6"),
        F::Json => ("json", ""),
        F::Data | F::Link | F::DynamicLink | F::Select | F::ReadOnly | F::Color | F::Icon | F::Phone => {
            ("varchar", "140")
        }
        F::Autocomplete => ("varchar", "140"),
        _ => return None,
    })
}

/// Tipe kolom untuk satu field, mis. `varchar(140)` atau `decimal(21,9)`. Setara `get_definition()`.
pub fn column_type(field: &DocField, dialect: Dialect) -> Option<String> {
    let ft = if field.fieldtype == FieldType::Int && field.length > 11 {
        &FieldType::LongInt
    } else {
        &field.fieldtype
    };
    let (coltype, size) = type_map(ft, dialect)?;
    let mut size = size.to_string();
    if field.fieldtype.is_float_like() {
        let width = if field.length > 0 { field.length } else { 21 };
        let set = field
            .precision
            .as_deref()
            .and_then(|p| p.trim().parse::<i64>().ok());
        let mut precision = set.unwrap_or(9);
        if field.length <= 0 {
            precision = precision.max(9);
        }
        size = format!("{width},{}", precision.min(width));
    }
    if field.length > 0 {
        match coltype {
            "varchar" => size = field.length.max(64).to_string(),
            // Frappe juga menulis `int(n)` untuk Postgres, tetapi itu tidak valid di sana.
            "int" if field.length < 11 && dialect == Dialect::MariaDb => size = field.length.to_string(),
            _ => {}
        }
    }
    Some(if size.is_empty() {
        coltype.to_string()
    } else {
        format!("{coltype}({size})")
    })
}

/// Definisi kolom lengkap (`NOT NULL`, `DEFAULT`, `UNIQUE`). Setara `DbColumn.get_definition()`.
pub fn column_definition(field: &DocField, dialect: Dialect) -> Option<String> {
    let mut def = column_type(field, dialect)?;
    let ft = &field.fieldtype;
    let default = field.default.as_deref().unwrap_or("");
    let not_null = ft.is_float_like() || matches!(ft, FieldType::Check | FieldType::Int);
    if not_null {
        def.push_str(" NOT NULL");
    }
    if matches!(ft, FieldType::Check | FieldType::Int) {
        let v = crate::num::cint(&frappe_meta::serde_json::Value::String(default.into()), 0);
        def.push_str(&format!(" DEFAULT {v}"));
    } else if ft.is_float_like() {
        let v = crate::num::flt(&frappe_meta::serde_json::Value::String(default.into()));
        def.push_str(&format!(" DEFAULT {}", python_float(v)));
    } else if !default.is_empty() && !is_dynamic_default(default) {
        let escaped = match dialect {
            Dialect::MariaDb => default.replace('\\', "\\\\").replace('\'', "\\'"),
            Dialect::Postgres => default.replace('\'', "''"),
        };
        def.push_str(&format!(" DEFAULT '{escaped}'"));
    }
    if field.unique && !def.starts_with("text") && !def.starts_with("longtext") {
        def.push_str(" UNIQUE");
    }
    Some(def)
}

/// Default yang dihitung per dokumen (`DEFAULT_SHORTCUTS` atau `:fieldname`).
pub fn is_dynamic_default(default: &str) -> bool {
    const SHORTCUTS: &[&str] = &[
        "_Login",
        "__user",
        "user_fullname",
        "_Full Name",
        "Today",
        "__today",
        "now",
        "Now",
    ];
    SHORTCUTS.contains(&default) || default.starts_with(':')
}

/// Format `float` Python: `0.0`, `12.5`.
fn python_float(v: frappe_meta::rust_decimal::Decimal) -> String {
    let s = v.normalize().to_string();
    if s.contains('.') { s } else { format!("{s}.0") }
}

/// Field yang punya kolom di tabel DocType ini (tanpa kolom standar dan field virtual).
pub fn columns(dt: &DocType) -> impl Iterator<Item = &DocField> {
    let mut seen = std::collections::HashSet::new();
    dt.value_fields().filter(move |f| {
        !f.is_virtual()
            && !DEFAULT_COLUMNS.contains(&f.fieldname.as_str())
            && (!dt.istable || !CHILD_TABLE_COLUMNS.contains(&f.fieldname.as_str()))
            && seen.insert(f.fieldname.as_str())
    })
}

/// Field yang diberi index biasa: `search_index` dengan kolom bukan teks.
fn indexed(dt: &DocType, dialect: Dialect) -> impl Iterator<Item = &DocField> {
    columns(dt).filter(move |f| {
        f.search_index
            && column_type(f, dialect).is_some_and(|t| !t.starts_with("text") && !t.starts_with("longtext"))
    })
}

/// Perintah pembuatan tabel satu DocType, sama dengan `MariaDBTable.create()` / `PostgresTable.create()`.
/// MariaDB menghasilkan satu perintah; Postgres menambah `CREATE INDEX` per kolom.
pub fn create_table(dt: &DocType, dialect: Dialect) -> Vec<String> {
    let pg = dialect == Dialect::Postgres;
    let quote = |c: &str| if pg { format!("\"{c}\"") } else { format!("`{c}`") };
    let mut defs: Vec<String> = columns(dt)
        .filter_map(|f| column_definition(f, dialect).map(|d| format!("{} {d}", quote(&f.fieldname))))
        .collect();
    if !dt.istable {
        defs.extend(OPTIONAL_COLUMNS.iter().map(|c| format!("{} text", quote(c))));
    }
    let mut index_fields: Vec<&str> = if dt.istable {
        vec!["parent"]
    } else if dt.sort_field.as_deref() == Some("modified") {
        vec!["creation", "modified"]
    } else {
        vec!["creation"]
    };
    if !pg {
        defs.extend(
            indexed(dt, dialect)
                .filter(|f| !f.unique)
                .map(|f| format!("index `{0}`(`{0}`)", f.fieldname)),
        );
    }
    if dt.istable {
        defs.extend(
            CHILD_TABLE_COLUMNS
                .iter()
                .map(|c| format!("{c} varchar({VARCHAR_LEN})")),
        );
    }
    if !pg {
        defs.extend(index_fields.iter().map(|c| format!("index {c}({c})")));
    }
    let name_col = match dt.autoname.as_deref() {
        Some("autoincrement") if !dt.issingle => "name bigint primary key".to_string(),
        _ => format!("name varchar({VARCHAR_LEN}) primary key"),
    };
    let table = format!("tab{}", dt.name);
    let (datetime, tinyint, int) = if pg {
        ("timestamp", "smallint", "bigint")
    } else {
        ("datetime", "tinyint", "int")
    };
    let mut sql = vec![format!(
        "create table {} (\n\t{name_col},\n\tcreation {datetime}(6),\n\tmodified {datetime}(6),\n\t\
         modified_by varchar({VARCHAR_LEN}),\n\towner varchar({VARCHAR_LEN}),\n\t\
         docstatus {tinyint} not null default '0',\n\tidx {int} not null default '0',\n\t{})",
        quote(&table),
        defs.join(",\n\t")
    )];
    if pg {
        index_fields.extend(indexed(dt, dialect).map(|f| f.fieldname.as_str()));
        sql.extend(index_fields.iter().map(|c| {
            format!(
                "CREATE INDEX IF NOT EXISTS \"{}\" ON \"{table}\"(\"{c}\")",
                pg_index_name(&table, c)
            )
        }));
    } else {
        sql[0].push_str(
            "\nENGINE=InnoDB\nROW_FORMAT=DYNAMIC\nCHARACTER SET=utf8mb4\nCOLLATE=utf8mb4_unicode_ci",
        );
    }
    sql
}

/// Nama index satu kolom di Postgres (`get_qualified_index_name`), dipotong ke 63 byte seperti Frappe.
fn pg_index_name(table: &str, field: &str) -> String {
    let base = format!("{table}_{field}");
    let name = format!("{base}_index");
    if name.len() <= 63 {
        return name;
    }
    let cut = (0..=52).rev().find(|i| name.is_char_boundary(*i)).unwrap_or(0);
    format!(
        "{}_{}",
        &name[..cut],
        &format!("{:x}", md5::compute(base.as_bytes()))[..10]
    )
}

/// Tabel `tabSeries` untuk naming series (dari `framework_*.sql` Frappe).
pub fn series_table(dialect: Dialect) -> String {
    match dialect {
        Dialect::MariaDb => {
            "create table `tabSeries` (`name` varchar(100), `current` int(10) not null default 0, \
                             primary key(`name`)) ENGINE=InnoDB"
                .into()
        }
        Dialect::Postgres => {
            "create table \"tabSeries\" (\"name\" varchar(100), \"current\" bigint not null default 0, \
                              primary key (\"name\"))"
                .into()
        }
    }
}

/// `tabSingles`: nilai Single DocType per field, sama dengan `framework.sql` / `framework_postgres.sql` Frappe.
pub fn singles_table(dialect: Dialect) -> String {
    match dialect {
        Dialect::MariaDb => "create table `tabSingles` (`doctype` varchar(255), `field` varchar(255), \
                             `value` longtext, key `singles_doctype_field_index` (`doctype`, `field`)) ENGINE=InnoDB"
            .into(),
        Dialect::Postgres => "create table \"tabSingles\" (\"doctype\" varchar(255), \"field\" varchar(255), \
                              \"value\" text); create index \"singles_doctype_field_index\" on \"tabSingles\" \
                              (\"doctype\", \"field\")"
            .into(),
    }
}

/// `__Auth`: password dan secret terenkripsi, sama dengan `framework_mariadb.sql` / `framework_postgres.sql` Frappe.
pub fn auth_table(dialect: Dialect) -> String {
    match dialect {
        Dialect::MariaDb => "create table `__Auth` (`doctype` varchar(140) not null, `name` varchar(255) not null, \
                             `fieldname` varchar(140) not null, `password` text not null, \
                             `encrypted` tinyint not null default 0, primary key (`doctype`, `name`, `fieldname`)) \
                             ENGINE=InnoDB ROW_FORMAT=DYNAMIC CHARACTER SET=utf8mb4 COLLATE=utf8mb4_unicode_ci"
            .into(),
        Dialect::Postgres => "create table \"__Auth\" (\"doctype\" varchar(140) not null, \"name\" varchar(255) not null, \
                              \"fieldname\" varchar(140) not null, \"password\" text not null, \
                              \"encrypted\" int not null default 0, primary key (\"doctype\", \"name\", \"fieldname\")); \
                              create index on \"__Auth\" (\"doctype\", \"name\", \"fieldname\")"
            .into(),
    }
}

#[cfg(test)]
mod tests {
    use frappe_meta::serde_json::{from_value, json};

    use super::*;

    fn field(v: frappe_meta::serde_json::Value) -> DocField {
        from_value(v).expect("field")
    }

    #[test]
    fn column_types_follow_frappe_rules() {
        let t = |v| column_definition(&field(v), Dialect::MariaDb);
        assert_eq!(
            t(json!({"fieldname": "a", "fieldtype": "Data"})).as_deref(),
            Some("varchar(140)")
        );
        assert_eq!(
            t(json!({"fieldname": "a", "fieldtype": "Data", "length": 10})).as_deref(),
            Some("varchar(64)")
        );
        assert_eq!(
            t(json!({"fieldname": "a", "fieldtype": "Currency"})).as_deref(),
            Some("decimal(21,9) NOT NULL DEFAULT 0.0")
        );
        assert_eq!(
            t(json!({"fieldname": "a", "fieldtype": "Float", "precision": "2", "length": 18})).as_deref(),
            Some("decimal(18,2) NOT NULL DEFAULT 0.0")
        );
        assert_eq!(
            t(json!({"fieldname": "a", "fieldtype": "Check", "default": "1"})).as_deref(),
            Some("tinyint(4) NOT NULL DEFAULT 1")
        );
        assert_eq!(
            t(json!({"fieldname": "a", "fieldtype": "Int", "length": 20})).as_deref(),
            Some("bigint(20) NOT NULL DEFAULT 0")
        );
        assert_eq!(
            t(json!({"fieldname": "a", "fieldtype": "Select", "default": "Open"})).as_deref(),
            Some("varchar(140) DEFAULT 'Open'")
        );
        assert_eq!(
            t(json!({"fieldname": "a", "fieldtype": "Date", "default": "Today"})).as_deref(),
            Some("date")
        );
        assert_eq!(
            t(json!({"fieldname": "a", "fieldtype": "Data", "unique": 1})).as_deref(),
            Some("varchar(140) UNIQUE")
        );
        assert_eq!(t(json!({"fieldname": "a", "fieldtype": "Section Break"})), None);
    }

    #[test]
    fn creates_child_table_like_frappe() {
        let dt = DocType::from_json(
            r#"{"name": "Quality Goal Objective", "istable": 1, "fields": [
                {"fieldname": "objective", "fieldtype": "Text"},
                {"fieldname": "uom", "fieldtype": "Link", "options": "UOM", "search_index": 1}]}"#,
        )
        .expect("doctype");
        let sql = create_table(&dt, Dialect::MariaDb).join(";");
        assert!(
            sql.starts_with("create table `tabQuality Goal Objective` (\n\tname varchar(140) primary key,")
        );
        assert!(sql.contains(
            "`objective` text,\n\t`uom` varchar(140),\n\tindex `uom`(`uom`),\n\tparent varchar(140)"
        ));
        assert!(sql.contains("index parent(parent))"));
        assert!(!sql.contains("_user_tags"), "child table has no optional columns");

        let pg = create_table(&dt, Dialect::Postgres);
        assert!(pg[0].starts_with(
            "create table \"tabQuality Goal Objective\" (\n\tname varchar(140) primary key,\n\t\
             creation timestamp(6),"
        ));
        assert!(pg[0].contains("idx bigint not null default '0',\n\t\"objective\" text,\n\t\"uom\" varchar(140),\n\tparent varchar(140)"));
        assert_eq!(
            pg[1..],
            [
                "CREATE INDEX IF NOT EXISTS \"tabQuality Goal Objective_parent_index\" ON \"tabQuality Goal Objective\"(\"parent\")",
                "CREATE INDEX IF NOT EXISTS \"tabQuality Goal Objective_uom_index\" ON \"tabQuality Goal Objective\"(\"uom\")",
            ]
        );
    }

    #[test]
    fn postgres_types_and_index_names() {
        let t = |v| column_definition(&field(v), Dialect::Postgres);
        assert_eq!(
            t(json!({"fieldname": "a", "fieldtype": "Check"})).as_deref(),
            Some("smallint NOT NULL DEFAULT 0")
        );
        assert_eq!(
            t(json!({"fieldname": "a", "fieldtype": "Int", "length": 5})).as_deref(),
            Some("int NOT NULL DEFAULT 0")
        );
        assert_eq!(
            t(json!({"fieldname": "a", "fieldtype": "Datetime"})).as_deref(),
            Some("timestamp")
        );
        assert_eq!(
            t(json!({"fieldname": "a", "fieldtype": "Code", "default": "it's"})).as_deref(),
            Some("text DEFAULT 'it''s'")
        );
        // Nilai acuan dari get_qualified_index_name() Frappe (nama > 63 byte dipotong + md5).
        assert_eq!(
            pg_index_name("tabQuality Feedback Template Parameter", "parameter_description"),
            "tabQuality Feedback Template Parameter_parameter_des_25322583e6"
        );
    }
}
