//! Query generik (FRM-03-003): `frappe.get_all`, `frappe.get_list`, `frappe.db.get_value`, `exists`, `count`.
//!
//! Port aturan filter dari `frappe/database/query.py` (`_build_criterion_for_simple_filter`, `_should_apply_ifnull`,
//! `IFNULL_FALLBACK_VALUES`, `IS_SET_EMPTY_VALUES`) dan `operator_map.py`. Setiap [`Filter`] dinormalkan sekali
//! menjadi [`Condition`]; kondisi yang sama dievaluasi di memori ([`run_in_memory`], dipakai `MemoryStore`) atau
//! diterjemahkan ke SQL oleh `PgStore`, jadi hasil keduanya sama. Perbandingan mengikuti PostgreSQL: `like` tidak
//! peka huruf besar-kecil (`ILIKE`), `not like` peka, dan NULL di urutan menaik ada di akhir. Urutan teks di memori
//! per byte, di PostgreSQL menurut collation database.
//!
//! Operator: `=`, `!=`, `<`, `>`, `<=`, `>=`, `like`, `not like`, `in`, `not in`, `between`, `is` (`set`/`not set`).
//! Belum: `timespan`/`previous`/`next`, `descendants of`/`ancestors of`, filter bertingkat, field tabel anak atau
//! link (`items.qty`), `group_by`, `distinct`, dan field berupa fungsi SQL (`count(name)`).

use std::cmp::Ordering;
use std::collections::HashSet;

use frappe_meta::serde_json::Value;
use frappe_meta::{DocType, FieldType};

use crate::conf::truthy;
use crate::schema::{CHILD_TABLE_COLUMNS, DEFAULT_COLUMNS, OPTIONAL_COLUMNS, columns};
use crate::store::Row;
use crate::{Ctx, Error, Result, num, permissions, single};

/// Filter seperti yang ditulis pemanggil: `[field, operator, nilai]`.
#[derive(Debug, Clone, PartialEq)]
pub struct Filter {
    /// Nama field, `` `field` `` atau `` `tab<DocType>`.`field` ``.
    pub field: String,
    /// Operator Frappe, mis. `=`, `in`, `like`, `is`.
    pub op: String,
    /// Nilai; untuk `in`/`not in` berupa list atau teks dipisah koma, untuk `between` list dua nilai.
    pub value: Value,
}

impl Filter {
    /// `[field, op, value]`.
    pub fn new(field: impl Into<String>, op: impl Into<String>, value: impl Into<Value>) -> Filter {
        Filter {
            field: field.into(),
            op: op.into(),
            value: value.into(),
        }
    }

    /// `{field: value}`.
    pub fn eq(field: impl Into<String>, value: impl Into<Value>) -> Filter {
        Filter::new(field, "=", value)
    }
}

/// Filter dari bentuk JSON Frappe: `{"field": nilai}`, `{"field": ["op", nilai]}`, `[["field", "op", nilai]]`,
/// `[["<doctype>", "field", "op", nilai]]`, atau teks berupa nama dokumen (`{"name": teks}`).
pub fn filters_from_json(doctype: &str, filters: &Value) -> Result<Vec<Filter>> {
    let unsupported = |item: &Value| Error::validation(format!("Filter tidak didukung: {item}"));
    match filters {
        Value::Null => Ok(Vec::new()),
        Value::String(name) => Ok(vec![Filter::eq("name", name.as_str())]),
        Value::Object(map) => Ok(map
            .iter()
            .map(|(field, v)| match v.as_array().map(Vec::as_slice) {
                Some([Value::String(op), value]) => Filter::new(field.as_str(), op.as_str(), value.clone()),
                _ => Filter::eq(field.as_str(), v.clone()),
            })
            .collect()),
        Value::Array(items) => items
            .iter()
            .map(|item| match item.as_array().map(Vec::as_slice) {
                Some([Value::String(field), Value::String(op), value]) => {
                    Ok(Filter::new(field.as_str(), op.as_str(), value.clone()))
                }
                Some([Value::String(dt), Value::String(field), Value::String(op), value])
                    if dt == doctype =>
                {
                    Ok(Filter::new(field.as_str(), op.as_str(), value.clone()))
                }
                _ => Err(unsupported(item)),
            })
            .collect(),
        other => Err(unsupported(other)),
    }
}

/// Jenis kolom untuk perbandingan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Teks (varchar, text).
    Text,
    /// Angka (Int, Check, Float, Currency, ...).
    Number,
    /// Date.
    Date,
    /// Datetime.
    Datetime,
    /// Time.
    Time,
    /// JSON, dibandingkan sebagai teks.
    Json,
}

/// Operator setelah normalisasi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    /// `=`.
    Eq,
    /// `!=`.
    Ne,
    /// `<`.
    Lt,
    /// `>`.
    Gt,
    /// `<=`.
    Le,
    /// `>=`.
    Ge,
    /// `like`; di PostgreSQL menjadi `ILIKE` (tidak peka huruf besar-kecil).
    Like,
    /// `not like` (peka huruf besar-kecil, seperti Frappe di PostgreSQL).
    NotLike,
    /// `in`.
    In,
    /// `not in`.
    NotIn,
    /// `between` (dua nilai).
    Between,
    /// `kolom IS NULL`.
    IsNull,
    /// `kolom IS NOT NULL`.
    IsNotNull,
    /// `kolom IS NULL OR kolom = nilai`.
    NullOrEq,
    /// Selalu benar atau selalu salah (`in`/`not in` dengan list kosong).
    Always(bool),
}

/// Kondisi siap dijalankan di store.
#[derive(Debug, Clone, PartialEq)]
pub struct Condition {
    /// Kolom tabel.
    pub column: String,
    /// Jenis kolom.
    pub kind: Kind,
    /// Operator.
    pub op: Op,
    /// Nilai pembanding: satu untuk perbandingan, banyak untuk `in`, dua untuk `between`.
    pub values: Vec<Value>,
    /// `IFNULL(kolom, fallback)` sebelum dibandingkan.
    pub fallback: Option<Value>,
}

/// Satu kunci urutan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Order {
    /// Kolom tabel.
    pub column: String,
    /// Menurun.
    pub desc: bool,
    /// Jenis kolom.
    pub kind: Kind,
}

/// Kunci baris hasil query (`for_update`, `wait`, `skip_locked` di `frappe.db.get_values`). `MemoryStore`
/// mengabaikannya.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowLock {
    /// `for update`: tunggu sampai baris bebas.
    Wait,
    /// `for update nowait` (`wait=False`): langsung [`Error::LockTimeout`] bila baris terkunci.
    NoWait,
    /// `for update skip locked`: lewati baris yang sedang dikunci.
    SkipLocked,
}

/// Query siap jalan di [`Store::query`](crate::Store::query).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StoreQuery {
    /// Kolom yang dibaca; kosong berarti semua. `name` selalu ikut.
    pub columns: Vec<String>,
    /// Semua harus benar.
    pub conditions: Vec<Condition>,
    /// Bila tidak kosong, minimal satu harus benar.
    pub or_conditions: Vec<Condition>,
    /// Urutan.
    pub order: Vec<Order>,
    /// Ambil hanya baris pertama menurut `order` untuk tiap gabungan nilai kolom ini. Urutan antar-gabungan tidak
    /// dijamin.
    pub distinct_on: Vec<String>,
    /// Bila `order` kosong, minta urutan [`Store::find`](crate::Store::find) untuk pengurutan stabil lanjutan.
    pub find_order: bool,
    /// Baris yang dilewati.
    pub offset: usize,
    /// Jumlah baris maksimum.
    pub limit: Option<usize>,
    /// Kunci baris sampai transaksi selesai.
    pub lock: Option<RowLock>,
}

impl StoreQuery {
    /// Apakah `column` ikut dibaca. `find_order` mengurutkan kolom hasil `idx`, jadi kolom itu harus ada.
    pub(crate) fn reads(&self, column: &str) -> bool {
        self.columns.is_empty()
            || column == "name"
            || (self.find_order && column == "idx")
            || self.columns.iter().any(|c| c == column)
    }

    /// Query yang sama tanpa `offset`/`limit`.
    pub fn unpaged(&self) -> StoreQuery {
        StoreQuery {
            offset: 0,
            limit: None,
            ..self.clone()
        }
    }
}

/// Kolom tabel `meta`: kolom standar, kolom anak atau opsional, lalu field DocType.
pub(crate) fn all_columns(meta: &DocType) -> Vec<String> {
    let extra: &[&str] = if meta.istable {
        CHILD_TABLE_COLUMNS
    } else {
        OPTIONAL_COLUMNS
    };
    DEFAULT_COLUMNS
        .iter()
        .chain(extra)
        .map(|c| (*c).to_string())
        .chain(columns(meta).map(|f| f.fieldname.clone()))
        .collect()
}

/// Nama kolom dari `field`, `` `field` `` atau `` `tab<DocType>`.`field` ``; error bila bukan kolom tabel.
pub(crate) fn column_name(meta: &DocType, cols: &[String], field: &str) -> Result<String> {
    let bare = field.replace('`', "");
    let prefix = format!("tab{}.", meta.name);
    let name = bare.strip_prefix(&prefix).unwrap_or(&bare).trim();
    if cols.iter().any(|c| c == name) {
        Ok(name.to_string())
    } else {
        Err(Error::validation(format!(
            "Field not permitted in query: {field}"
        )))
    }
}

/// Tipe field kolom, termasuk kolom standar (`get_default_df`).
fn field_type(meta: &DocType, column: &str) -> Option<FieldType> {
    match column {
        "creation" | "modified" => Some(FieldType::Datetime),
        "docstatus" | "idx" => Some(FieldType::Int),
        "name" | "owner" | "modified_by" | "parent" | "parenttype" | "parentfield" => Some(FieldType::Data),
        _ => meta.field(column).map(|f| f.fieldtype.clone()),
    }
}

fn kind_of(ft: Option<&FieldType>) -> Kind {
    use FieldType as F;
    match ft {
        Some(
            F::Int | F::LongInt | F::Check | F::Float | F::Currency | F::Percent | F::Duration | F::Rating,
        ) => Kind::Number,
        Some(F::Date) => Kind::Date,
        Some(F::Datetime) => Kind::Datetime,
        Some(F::Time) => Kind::Time,
        Some(F::Json) => Kind::Json,
        _ => Kind::Text,
    }
}

/// `IS_SET_EMPTY_VALUES`: nilai yang juga dianggap kosong oleh `is set`; `None` berarti hanya NULL.
fn is_set_empty(ft: Option<&FieldType>) -> Option<Value> {
    match kind_of(ft) {
        Kind::Number => Some(Value::from(0)),
        Kind::Time => Some(Value::from("00:00:00")),
        Kind::Date | Kind::Datetime => None,
        Kind::Text | Kind::Json => Some(Value::from("")),
    }
}

/// `IFNULL_FALLBACK_VALUES`.
fn ifnull_fallback(ft: Option<&FieldType>) -> Value {
    match kind_of(ft) {
        Kind::Date | Kind::Datetime => Value::from("0001-01-01"),
        _ => is_set_empty(ft).unwrap_or(Value::Null),
    }
}

/// `_is_field_nullable`.
fn nullable(meta: &DocType, column: &str) -> bool {
    !matches!(column, "name" | "modified" | "creation")
        && !meta.field(column).is_some_and(|f| {
            matches!(
                f.fieldtype,
                FieldType::Check
                    | FieldType::Float
                    | FieldType::Int
                    | FieldType::Currency
                    | FieldType::Percent
            )
        })
}

/// `_should_apply_ifnull` (mode `db_query_compat`).
fn should_apply_ifnull(meta: &DocType, column: &str, kind: Kind, op: &str, value: &Value) -> bool {
    if !nullable(meta, column) || value.is_null() || matches!(op, "like" | "is") {
        return false;
    }
    if op == "=" && truthy(value) {
        return false;
    }
    let dated = matches!(kind, Kind::Date | Kind::Datetime) || matches!(column, "creation" | "modified");
    match op {
        ">" | ">=" | "between" if dated => false,
        "in" => value
            .as_array()
            .is_some_and(|items| items.iter().any(|v| v.is_null() || v.as_str() == Some(""))),
        _ => true,
    }
}

fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Bool(b) => u8::from(*b).to_string(),
        other => other.to_string(),
    }
}

/// Nilai `in`/`not in`: list, teks dipisah koma, atau satu nilai.
fn list_values(value: &Value) -> Vec<Value> {
    match value {
        Value::Array(items) => items.clone(),
        Value::Null => Vec::new(),
        Value::String(s) => s.split(',').map(|p| Value::from(p.trim())).collect(),
        other => vec![other.clone()],
    }
}

/// Normalisasi satu filter untuk DocType `meta` (`_build_criterion_for_simple_filter`).
pub fn condition(meta: &DocType, filter: &Filter) -> Result<Condition> {
    let cols = all_columns(meta);
    let column = column_name(meta, &cols, &filter.field)?;
    let ft = field_type(meta, &column);
    let kind = kind_of(ft.as_ref());
    let op = filter.op.trim().to_lowercase();
    let make = |op: Op, values: Vec<Value>, fallback: Option<Value>| Condition {
        column: column.clone(),
        kind,
        op,
        values,
        fallback,
    };
    let value = &filter.value;
    match op.as_str() {
        "is" => {
            let empty = is_set_empty(ft.as_ref());
            return match (text(value).to_lowercase().as_str(), empty) {
                ("set", None) => Ok(make(Op::IsNotNull, Vec::new(), None)),
                ("set", Some(e)) => Ok(make(Op::Ne, vec![e], None)),
                ("not set", None) => Ok(make(Op::IsNull, Vec::new(), None)),
                ("not set", Some(e)) => Ok(make(Op::NullOrEq, vec![e], None)),
                _ => Err(Error::validation(
                    "`is` operator only supports `set` and `not set` as value",
                )),
            };
        }
        "in" | "not in" => {
            let negate = op == "not in";
            let mut values = if value.is_null() {
                vec![Value::from("")]
            } else {
                list_values(value)
            };
            if values.is_empty() {
                return Ok(make(Op::Always(negate), Vec::new(), None));
            }
            let fallback = ifnull_fallback(ft.as_ref());
            if negate {
                for v in values.iter_mut().filter(|v| v.is_null()) {
                    *v = fallback.clone();
                }
            }
            let apply = should_apply_ifnull(meta, &column, kind, &op, &Value::Array(values.clone()));
            let op = if negate { Op::NotIn } else { Op::In };
            return Ok(make(op, values, apply.then_some(fallback)));
        }
        "between" => {
            let Some([from, to]) = value.as_array().map(Vec::as_slice) else {
                return Err(Error::validation(format!("between butuh dua nilai: {value}")));
            };
            let (mut from, mut to) = (from.clone(), to.clone());
            if kind == Kind::Datetime {
                // `_apply_datetime_field_filter_conversion`: tanggal saja berarti seluruh hari.
                if text(&from).len() == 10 {
                    from = Value::from(format!("{} 00:00:00.000000", text(&from)));
                }
                if text(&to).len() == 10 {
                    to = Value::from(format!("{} 23:59:59.999999", text(&to)));
                }
            }
            let apply = should_apply_ifnull(meta, &column, kind, &op, value);
            return Ok(make(
                Op::Between,
                vec![from, to],
                apply.then(|| ifnull_fallback(ft.as_ref())),
            ));
        }
        _ => {}
    }
    let op_kind = match op.as_str() {
        "=" => Op::Eq,
        "!=" | "<>" => Op::Ne,
        "<" => Op::Lt,
        ">" => Op::Gt,
        "<=" | "=<" => Op::Le,
        ">=" | "=>" => Op::Ge,
        "like" => Op::Like,
        "not like" => Op::NotLike,
        other => {
            return Err(Error::validation(format!(
                "Operator filter {other} belum didukung di Rust"
            )));
        }
    };
    let fallback = ifnull_fallback(ft.as_ref());
    if value.is_null() {
        return Ok(if op_kind == Op::Ne {
            make(Op::Ne, vec![fallback], None)
        } else {
            make(Op::IsNull, Vec::new(), None)
        });
    }
    if should_apply_ifnull(meta, &column, kind, &op, value) {
        if fallback == *value {
            match op_kind {
                Op::Eq => return Ok(make(Op::NullOrEq, vec![value.clone()], None)),
                Op::Ne => return Ok(make(Op::Ne, vec![value.clone()], None)),
                _ => {}
            }
        }
        return Ok(make(op_kind, vec![value.clone()], Some(fallback)));
    }
    Ok(make(op_kind, vec![value.clone()], None))
}

/// Urutan dari `order_by` (`field [asc|desc], ...`), atau `sort_field`/`sort_order` DocType bila kosong
/// (`_apply_default_order_by`, termasuk `sort_field` berisi beberapa field).
pub fn order(meta: &DocType, order_by: Option<&str>) -> Result<Vec<Order>> {
    let cols = all_columns(meta);
    let default_order = meta
        .sort_order
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or("desc")
        .to_string();
    let (spec, default_dir) = match order_by.map(str::trim).filter(|o| !o.is_empty()) {
        Some(spec) => (spec.to_string(), "asc".to_string()),
        None => (
            meta.sort_field
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or("creation")
                .to_string(),
            default_order,
        ),
    };
    spec.split(',')
        .map(|part| {
            let words: Vec<&str> = part.split_whitespace().collect();
            let (field, desc) = match words[..] {
                [field] => (field, default_dir.eq_ignore_ascii_case("desc")),
                [field, dir] if dir.eq_ignore_ascii_case("asc") => (field, false),
                [field, dir] if dir.eq_ignore_ascii_case("desc") => (field, true),
                _ => return Err(Error::validation(format!("order_by tidak didukung: {part}"))),
            };
            let column = column_name(meta, &cols, field)?;
            let kind = kind_of(field_type(meta, &column).as_ref());
            Ok(Order { column, desc, kind })
        })
        .collect()
}

/// Perbandingan dua nilai bukan NULL menurut jenis kolom.
fn compare(kind: Kind, a: &Value, b: &Value) -> Option<Ordering> {
    if a.is_null() || b.is_null() {
        return None;
    }
    Some(match kind {
        Kind::Number => num::flt(a).cmp(&num::flt(b)),
        _ => text(a).cmp(&text(b)),
    })
}

/// `LIKE` dengan `%`, `_`, dan escape `\\`; `ILIKE` bila `ignore_case`.
fn like(value: &str, pattern: &str, ignore_case: bool) -> bool {
    fn go(v: &[char], p: &[char]) -> bool {
        match p.split_first() {
            None => v.is_empty(),
            Some(('%', rest)) => (0..=v.len()).any(|i| go(&v[i..], rest)),
            Some(('_', rest)) => !v.is_empty() && go(&v[1..], rest),
            Some(('\\', rest)) if !rest.is_empty() => v.first() == rest.first() && go(&v[1..], &rest[1..]),
            Some((c, rest)) => v.first() == Some(c) && go(&v[1..], rest),
        }
    }
    let fold = |s: &str| {
        if ignore_case {
            s.to_lowercase()
        } else {
            s.to_string()
        }
    };
    let v: Vec<char> = fold(value).chars().collect();
    let p: Vec<char> = fold(pattern).chars().collect();
    go(&v, &p)
}

/// Evaluasi satu kondisi pada satu baris, dengan aturan NULL SQL.
pub fn matches(c: &Condition, row: &Row) -> bool {
    let raw = row.get(&c.column).unwrap_or(&Value::Null);
    let value = if raw.is_null() {
        c.fallback.as_ref().unwrap_or(raw)
    } else {
        raw
    };
    let first = c.values.first().unwrap_or(&Value::Null);
    let cmp = |other: &Value| compare(c.kind, value, other);
    match c.op {
        Op::Always(result) => result,
        Op::IsNull => raw.is_null(),
        Op::IsNotNull => !raw.is_null(),
        Op::NullOrEq => raw.is_null() || compare(c.kind, raw, first) == Some(Ordering::Equal),
        _ if value.is_null() => false,
        Op::Eq => cmp(first) == Some(Ordering::Equal),
        Op::Ne => cmp(first).is_some_and(Ordering::is_ne),
        Op::Lt => cmp(first) == Some(Ordering::Less),
        Op::Gt => cmp(first) == Some(Ordering::Greater),
        Op::Le => cmp(first).is_some_and(Ordering::is_le),
        Op::Ge => cmp(first).is_some_and(Ordering::is_ge),
        Op::Like => !first.is_null() && like(&text(value), &text(first), true),
        Op::NotLike => !first.is_null() && !like(&text(value), &text(first), false),
        Op::In => c.values.iter().any(|v| cmp(v) == Some(Ordering::Equal)),
        Op::NotIn => c.values.iter().all(|v| cmp(v).is_some_and(Ordering::is_ne)),
        Op::Between => match c.values.as_slice() {
            [from, to] => cmp(from).is_some_and(Ordering::is_ge) && cmp(to).is_some_and(Ordering::is_le),
            _ => false,
        },
    }
}

/// Urutan dua baris; NULL dianggap paling besar, seperti PostgreSQL.
fn compare_rows(order: &[Order], a: &Row, b: &Row) -> Ordering {
    order
        .iter()
        .map(|o| {
            let (x, y) = (
                a.get(&o.column).unwrap_or(&Value::Null),
                b.get(&o.column).unwrap_or(&Value::Null),
            );
            let ord = match (x.is_null(), y.is_null()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => compare(o.kind, x, y).unwrap_or(Ordering::Equal),
            };
            if o.desc { ord.reverse() } else { ord }
        })
        .find(|o| o.is_ne())
        .unwrap_or(Ordering::Equal)
}

/// Jalankan `query` pada baris di memori: saring, urutkan, lalu potong.
pub fn run_in_memory(rows: Vec<Row>, query: &StoreQuery) -> Vec<Row> {
    let mut rows: Vec<Row> = rows
        .into_iter()
        .filter(|row| {
            query.conditions.iter().all(|c| matches(c, row))
                && (query.or_conditions.is_empty() || query.or_conditions.iter().any(|c| matches(c, row)))
        })
        .collect();
    if !query.order.is_empty() {
        rows.sort_by(|a, b| compare_rows(&query.order, a, b));
    }
    if !query.distinct_on.is_empty() {
        let mut seen = HashSet::new();
        rows.retain(|row| {
            let key: Vec<String> = query
                .distinct_on
                .iter()
                .map(|c| row.get(c).unwrap_or(&Value::Null).to_string())
                .collect();
            seen.insert(key)
        });
    }
    let mut rows = page(rows, query.offset, query.limit);
    for row in &mut rows {
        row.retain(|column, _| query.reads(column));
    }
    rows
}

/// Lewati `offset` baris lalu ambil paling banyak `limit`.
pub fn page(rows: Vec<Row>, offset: usize, limit: Option<usize>) -> Vec<Row> {
    rows.into_iter()
        .skip(offset)
        .take(limit.unwrap_or(usize::MAX))
        .collect()
}

/// Argumen `frappe.get_list`/`get_all`.
#[derive(Debug, Clone, PartialEq)]
pub struct ListQuery {
    /// Field yang dikembalikan: nama field, `*`, atau `field as alias`. Bawaan `["name"]`.
    pub fields: Vec<String>,
    /// Filter (semua harus cocok).
    pub filters: Vec<Filter>,
    /// Filter OR (minimal satu harus cocok bila tidak kosong).
    pub or_filters: Vec<Filter>,
    /// `field [asc|desc], ...`; `None` memakai urutan DocType.
    pub order_by: Option<String>,
    /// Baris yang dilewati.
    pub limit_start: usize,
    /// Jumlah baris maksimum; `None` tanpa batas.
    pub limit: Option<usize>,
    /// Kunci baris hasil (`for_update=True`).
    pub lock: Option<RowLock>,
}

impl Default for ListQuery {
    fn default() -> Self {
        ListQuery {
            fields: vec!["name".into()],
            filters: Vec::new(),
            or_filters: Vec::new(),
            order_by: None,
            limit_start: 0,
            limit: None,
            lock: None,
        }
    }
}

impl ListQuery {
    /// Query dengan filter `filters`.
    pub fn filtered(filters: Vec<Filter>) -> ListQuery {
        ListQuery {
            filters,
            ..ListQuery::default()
        }
    }

    /// Ganti field yang diambil.
    pub fn fields(mut self, fields: &[&str]) -> ListQuery {
        self.fields = fields.iter().map(|f| (*f).to_string()).collect();
        self
    }

    /// Ganti urutan.
    pub fn order_by(mut self, order_by: &str) -> ListQuery {
        self.order_by = Some(order_by.to_string());
        self
    }

    /// Batasi jumlah baris.
    pub fn limit(mut self, limit: usize) -> ListQuery {
        self.limit = Some(limit);
        self
    }

    /// Kunci baris hasil sampai transaksi selesai.
    pub fn lock(mut self, lock: RowLock) -> ListQuery {
        self.lock = Some(lock);
        self
    }
}

/// `(kolom, nama di hasil)` untuk setiap field yang diminta.
pub(crate) fn projection(meta: &DocType, fields: &[String]) -> Result<Vec<(String, String)>> {
    let cols = all_columns(meta);
    let mut out = Vec::new();
    for field in fields {
        let field = field.trim();
        if field == "*" {
            out.extend(cols.iter().map(|c| (c.clone(), c.clone())));
            continue;
        }
        let lower = field.to_ascii_lowercase();
        let (source, alias) = match lower.find(" as ") {
            Some(i) => (field[..i].trim(), Some(field[i + 4..].trim().replace('`', ""))),
            None => (field, None),
        };
        let column = column_name(meta, &cols, source)?;
        out.push((column.clone(), alias.unwrap_or(column)));
    }
    Ok(out)
}

/// [`StoreQuery`] dari [`ListQuery`] untuk DocType `meta`.
pub fn store_query(meta: &DocType, query: &ListQuery) -> Result<StoreQuery> {
    let conditions = |filters: &[Filter]| {
        filters
            .iter()
            .map(|f| condition(meta, f))
            .collect::<Result<Vec<_>>>()
    };
    Ok(StoreQuery {
        columns: Vec::new(),
        distinct_on: Vec::new(),
        conditions: conditions(&query.filters)?,
        or_conditions: conditions(&query.or_filters)?,
        order: order(meta, query.order_by.as_deref())?,
        find_order: false,
        offset: query.limit_start,
        limit: query.limit,
        lock: query.lock,
    })
}

fn project(rows: Vec<Row>, fields: &[(String, String)]) -> Vec<Row> {
    rows.into_iter()
        .map(|row| {
            fields
                .iter()
                .map(|(column, alias)| (alias.clone(), row.get(column).cloned().unwrap_or(Value::Null)))
                .collect()
        })
        .collect()
}

/// `frappe.get_all`: tanpa cek permission.
pub fn get_all(ctx: &mut Ctx<'_>, doctype: &str, query: &ListQuery) -> Result<Vec<Row>> {
    let meta = ctx.doctype(doctype)?;
    let fields = projection(meta, &query.fields)?;
    let store_query = store_query(meta, query)?;
    Ok(project(ctx.store.query(doctype, &store_query)?, &fields))
}

/// `frappe.get_list`: hanya baris yang boleh dilihat `ctx.user` ([`permissions::query_list`]). Field yang
/// `permlevel`-nya tidak boleh dibaca tidak bisa diminta (dibuang dari hasil).
pub fn get_list(ctx: &mut Ctx<'_>, doctype: &str, query: &ListQuery) -> Result<Vec<Row>> {
    if ctx.flags.ignore_permissions {
        return get_all(ctx, doctype, query);
    }
    let meta = ctx.doctype(doctype)?;
    let mut fields = projection(meta, &query.fields)?;
    let hidden = permissions::unreadable_fields(ctx, meta)?;
    fields.retain(|(column, _)| !hidden.contains(column));
    let store_query = store_query(meta, query)?;
    Ok(project(
        permissions::query_list(ctx, doctype, &store_query)?,
        &fields,
    ))
}

/// `frappe.db.get_value(doctype, filters, fieldname)`: nilai `field` baris pertama (urutan DocType), atau `None`
/// bila tidak ada. Single DocType dibaca dari `tabSingles`. Tanpa cek permission.
pub fn get_value(ctx: &mut Ctx<'_>, doctype: &str, filters: &[Filter], field: &str) -> Result<Option<Value>> {
    if ctx.doctype(doctype)?.issingle {
        return single::get_value(ctx, doctype, field).map(Some);
    }
    let row = get_values(ctx, doctype, filters, &[field])?;
    Ok(row.and_then(|mut r| r.values_mut().next().map(std::mem::take)))
}

/// `frappe.db.get_value(..., [fields], as_dict=True)`: baris pertama dengan `fields`, atau `None`.
pub fn get_values(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    filters: &[Filter],
    fields: &[&str],
) -> Result<Option<Row>> {
    let query = ListQuery::filtered(filters.to_vec()).fields(fields).limit(1);
    Ok(get_all(ctx, doctype, &query)?.into_iter().next())
}

/// `frappe.db.exists(doctype, filters)`: nama dokumen pertama yang cocok.
pub fn exists(ctx: &mut Ctx<'_>, doctype: &str, filters: &[Filter]) -> Result<Option<String>> {
    Ok(get_value(ctx, doctype, filters, "name")?.and_then(|v| v.as_str().map(str::to_string)))
}

/// `frappe.db.count(doctype, filters)`.
pub fn count(ctx: &mut Ctx<'_>, doctype: &str, filters: &[Filter]) -> Result<usize> {
    let meta = ctx.doctype(doctype)?;
    let mut store_query = store_query(meta, &ListQuery::filtered(filters.to_vec()))?;
    store_query.order.clear();
    Ok(ctx.store.query(doctype, &store_query)?.len())
}

#[cfg(test)]
mod tests {
    use frappe_meta::serde_json::json;

    use super::*;

    fn meta() -> Result<DocType> {
        Ok(DocType::from_json(
            &json!({"name": "Probe", "module": "Test", "fields": [
                {"fieldname": "title", "fieldtype": "Data"},
                {"fieldname": "qty", "fieldtype": "Int"},
                {"fieldname": "rate", "fieldtype": "Float"},
                {"fieldname": "due", "fieldtype": "Date"},
                {"fieldname": "at", "fieldtype": "Datetime"},
                {"fieldname": "duration", "fieldtype": "Duration"}
            ]})
            .to_string(),
        )?)
    }

    fn c(meta: &DocType, field: &str, op: &str, value: Value) -> Result<Condition> {
        condition(meta, &Filter::new(field, op, value))
    }

    #[test]
    fn ifnull_rules_like_frappe() -> Result<()> {
        let m = meta()?;
        let eq = c(&m, "title", "=", json!("A"))?;
        assert_eq!(
            (eq.op, eq.fallback),
            (Op::Eq, None),
            "= dengan nilai tidak memakai IFNULL"
        );
        assert_eq!(
            c(&m, "title", "=", json!(""))?.op,
            Op::NullOrEq,
            "= '' juga cocok dengan NULL"
        );
        let ne = c(&m, "title", "!=", json!("A"))?;
        assert_eq!(
            (ne.op, ne.fallback),
            (Op::Ne, Some(json!(""))),
            "!= memakai IFNULL"
        );
        assert_eq!(c(&m, "title", "!=", json!(""))?.fallback, None);
        assert_eq!(c(&m, "title", "=", Value::Null)?.op, Op::IsNull);
        assert_eq!(c(&m, "title", "!=", Value::Null)?.values, [json!("")]);
        assert_eq!(
            c(&m, "qty", "!=", json!(1))?.fallback,
            None,
            "Int tidak pernah NULL"
        );
        assert_eq!(c(&m, "due", ">", json!("2026-01-01"))?.fallback, None);
        assert_eq!(
            c(&m, "due", "<", json!("2026-01-01"))?.fallback,
            Some(json!("0001-01-01"))
        );
        assert_eq!(c(&m, "title", "in", json!(["A", "B"]))?.fallback, None);
        assert_eq!(c(&m, "title", "in", json!(["A", ""]))?.fallback, Some(json!("")));
        assert_eq!(
            c(&m, "title", "in", json!("A, B"))?.values,
            [json!("A"), json!("B")]
        );
        assert_eq!(c(&m, "title", "in", json!([]))?.op, Op::Always(false));
        assert_eq!(c(&m, "title", "not in", json!([]))?.op, Op::Always(true));
        assert_eq!(
            c(&m, "title", "not in", json!(["A", null]))?.values,
            [json!("A"), json!("")]
        );
        assert_eq!(c(&m, "title", "like", json!("%a%"))?.fallback, None);
        assert_eq!(
            c(&m, "title", "not like", json!("%a%"))?.fallback,
            Some(json!(""))
        );
        assert_eq!(c(&m, "duration", "is", json!("set"))?.values, [json!(0)]);
        assert_eq!(c(&m, "due", "is", json!("not set"))?.op, Op::IsNull);
        assert_eq!(c(&m, "title", "is", json!("not set"))?.op, Op::NullOrEq);
        assert_eq!(
            c(&m, "at", "between", json!(["2026-01-01", "2026-01-31"]))?.values,
            [
                json!("2026-01-01 00:00:00.000000"),
                json!("2026-01-31 23:59:59.999999")
            ]
        );
        assert!(c(&m, "title", "descendants of", json!("X")).is_err());
        assert!(c(&m, "nope", "=", json!(1)).is_err());
        assert!(c(&m, "title", "is", json!("kosong")).is_err());
        Ok(())
    }

    #[test]
    fn evaluates_like_postgres() -> Result<()> {
        let m = meta()?;
        let rows: Vec<Row> = [
            json!({"name": "a", "title": "Alpha", "qty": 5, "due": "2026-02-01"}),
            json!({"name": "b", "title": null, "qty": 0, "due": null}),
            json!({"name": "c", "title": "", "qty": 10, "due": "2026-01-01"}),
        ]
        .iter()
        .filter_map(|v| v.as_object().cloned())
        .collect();
        let names = |filters: Vec<Filter>, order_by: &str| -> Result<Vec<String>> {
            let q = store_query(&m, &ListQuery::filtered(filters).order_by(order_by))?;
            Ok(run_in_memory(rows.clone(), &q)
                .iter()
                .map(|r| r["name"].as_str().unwrap_or_default().to_string())
                .collect())
        };
        assert_eq!(
            names(vec![Filter::new("title", "!=", "Alpha")], "name")?,
            ["b", "c"]
        );
        assert_eq!(names(vec![Filter::eq("title", "")], "name")?, ["b", "c"]);
        assert_eq!(names(vec![Filter::new("title", "like", "%LPH%")], "name")?, ["a"]);
        assert_eq!(names(vec![Filter::new("title", "is", "set")], "name")?, ["a"]);
        assert_eq!(names(vec![Filter::new("qty", ">=", 5)], "qty desc")?, ["c", "a"]);
        assert_eq!(
            names(vec![Filter::new("due", "<", "2026-01-15")], "name")?,
            ["b", "c"]
        );
        assert_eq!(
            names(vec![Filter::new("title", "not in", json!(["Alpha"]))], "name")?,
            ["b", "c"]
        );
        assert_eq!(
            names(vec![], "due asc")?,
            ["c", "a", "b"],
            "NULL di akhir saat menaik"
        );
        assert_eq!(
            names(vec![], "due desc")?,
            ["b", "a", "c"],
            "NULL di awal saat menurun"
        );
        let q = StoreQuery {
            or_conditions: vec![
                condition(&m, &Filter::eq("name", "a"))?,
                condition(&m, &Filter::new("qty", ">", 7))?,
            ],
            order: order(&m, Some("name"))?,
            offset: 1,
            limit: Some(5),
            ..StoreQuery::default()
        };
        assert_eq!(run_in_memory(rows.clone(), &q).len(), 1, "or_filters lalu offset");
        Ok(())
    }

    #[test]
    fn default_order_and_projection() -> Result<()> {
        let mut m = meta()?;
        assert_eq!(
            order(&m, None)?,
            [Order {
                column: "creation".into(),
                desc: true,
                kind: Kind::Datetime
            }]
        );
        m.sort_field = Some("qty asc, title".into());
        m.sort_order = Some("DESC".into());
        let keys: Vec<(String, bool)> = order(&m, None)?.into_iter().map(|o| (o.column, o.desc)).collect();
        assert_eq!(keys, [("qty".to_string(), false), ("title".to_string(), true)]);
        assert_eq!(
            projection(&m, &["`tabProbe`.`title` as Judul".into(), "qty".into()])?,
            [
                ("title".to_string(), "Judul".to_string()),
                ("qty".to_string(), "qty".to_string())
            ]
        );
        assert!(projection(&m, &["count(name)".into()]).is_err());
        Ok(())
    }
}
