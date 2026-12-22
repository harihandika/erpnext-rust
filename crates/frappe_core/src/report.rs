//! Kerangka laporan (FRM-08-001): Script Report dalam Rust, pengganti `frappe/desk/query_report.py`.
//!
//! Modul mendaftarkan [`Report`] ke [`Registry::report`]. [`run`] mengecek role laporan dan permission `report`
//! DocType acuan, menyaring baris menurut User Permission pada kolom Link, menambah baris total, dan
//! [`to_csv`] mengekspor hasilnya.
//!
//! Belum: Query Report (SQL tidak ditulis di modul), Report Builder, Custom Report/kolom tambahan, Prepared Report,
//! ekspor Excel, dan chart/summary selain diteruskan apa adanya.

use frappe_meta::DocType;
use frappe_meta::rust_decimal::Decimal;
use frappe_meta::serde::{Deserialize, Serialize};
use frappe_meta::serde_json::{self, Value};

use crate::context::{Ctx, Registry};
use crate::method::Method;
use crate::num::flt;
use crate::permissions::{self, Perm};
use crate::store::Row;
use crate::{Error, Result};

/// Satu kolom laporan.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(crate = "frappe_meta::serde")]
pub struct Column {
    /// Kunci di baris data.
    pub fieldname: String,
    /// Judul kolom.
    pub label: String,
    /// Tipe field Frappe (`Data`, `Link`, `Currency`, ...).
    pub fieldtype: String,
    /// DocType untuk Link, atau field mata uang untuk Currency.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options: Option<String>,
    /// Lebar piksel.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    /// Kolom tidak dijumlahkan di baris total.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub disable_total: bool,
}

impl Column {
    /// Kolom `fieldname` berjudul `label`.
    pub fn new(fieldname: &str, label: &str, fieldtype: &str) -> Column {
        Column {
            fieldname: fieldname.into(),
            label: label.into(),
            fieldtype: fieldtype.into(),
            ..Column::default()
        }
    }

    /// Isi `options`.
    pub fn options(mut self, options: &str) -> Column {
        self.options = Some(options.into());
        self
    }
}

/// Hasil `execute(filters)`.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(crate = "frappe_meta::serde")]
pub struct ReportResult {
    /// Kolom.
    pub columns: Vec<Column>,
    /// Baris data, kunci = `fieldname` kolom.
    pub result: Vec<Row>,
    /// Pesan di atas laporan.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Data chart.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chart: Option<Value>,
    /// Ringkasan di atas tabel.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub report_summary: Option<Value>,
    /// Jangan tambah baris total walau laporan memintanya.
    #[serde(skip)]
    pub skip_total_row: bool,
    /// Baris terakhir adalah baris total.
    pub add_total_row: bool,
}

/// Definisi satu Script Report.
#[derive(Debug, Clone, Copy)]
pub struct Report {
    /// Nama Report, mis. `General Ledger`.
    pub name: &'static str,
    /// DocType acuan permission.
    pub ref_doctype: &'static str,
    /// Role yang boleh menjalankan (`Has Role` Report); kosong = semua.
    pub roles: &'static [&'static str],
    /// Tambah baris total.
    pub add_total_row: bool,
    /// `execute(filters)`.
    pub execute: fn(&mut Ctx<'_>, &Row) -> Result<ReportResult>,
}

fn text(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

fn find(ctx: &Ctx<'_>, name: &str) -> Result<Report> {
    ctx.registry
        .report_for(name)
        .ok_or_else(|| Error::not_found("Report", name))
}

/// `get_report_doc`: role laporan lalu permission `report` DocType acuan.
fn check(ctx: &mut Ctx<'_>, report: &Report) -> Result<()> {
    if ctx.flags.ignore_permissions || ctx.user == permissions::ADMINISTRATOR {
        return Ok(());
    }
    if !report.roles.is_empty() {
        let user = ctx.user.clone();
        let roles = permissions::roles(ctx, &user)?;
        if !report.roles.iter().any(|r| roles.iter().any(|x| x == r)) {
            return Err(Error::PermissionDenied(format!(
                "You don't have access to Report: {}",
                report.name
            )));
        }
    }
    if !permissions::has_permission(ctx, report.ref_doctype, Perm::Report, None)? {
        return Err(Error::PermissionDenied(format!(
            "You don't have permission to get a report on: {}",
            report.ref_doctype
        )));
    }
    Ok(())
}

/// Baris yang kolom Link-nya melanggar User Permission dibuang (`get_filtered_data`).
fn filter_by_user_permissions(ctx: &mut Ctx<'_>, columns: &[Column], rows: Vec<Row>) -> Result<Vec<Row>> {
    let rules = permissions::user_permissions(ctx)?;
    if rules.is_empty() {
        return Ok(rows);
    }
    let strict = ctx.permission.strict_user_permissions;
    let limited: Vec<(&str, Vec<&str>)> = columns
        .iter()
        .filter(|c| c.fieldtype == "Link")
        .filter_map(|c| {
            let doctype = c.options.as_deref()?;
            let allowed: Vec<&str> = rules.get(doctype)?.iter().map(|r| r.doc.as_str()).collect();
            Some((c.fieldname.as_str(), allowed))
        })
        .collect();
    Ok(rows
        .into_iter()
        .filter(|row| {
            limited.iter().all(|(field, allowed)| {
                let value = text(row.get(*field));
                (value.is_empty() && !strict) || allowed.contains(&value.as_str())
            })
        })
        .collect())
}

/// `add_total_row`: jumlah kolom angka, rata-rata kolom persen, dan label `Total` di kolom pertama.
fn total_row(columns: &[Column], rows: &[Row]) -> Row {
    let mut total = Row::new();
    for column in columns {
        let kind = column.fieldtype.as_str();
        let numeric = matches!(kind, "Currency" | "Int" | "Float" | "Percent" | "Duration");
        let mut value = Value::from("");
        if numeric && !column.disable_total {
            let mut sum: Decimal = rows
                .iter()
                .map(|r| flt(r.get(&column.fieldname).unwrap_or(&Value::Null)))
                .sum();
            if kind == "Percent" {
                sum /= Decimal::from(rows.len().max(1));
            }
            value = serde_json::from_str(&sum.normalize().to_string()).unwrap_or(Value::Null);
        }
        if kind == "Link" && column.options.as_deref() == Some("Currency") {
            value = rows
                .first()
                .and_then(|r| r.get(&column.fieldname))
                .cloned()
                .unwrap_or(Value::Null);
        }
        total.insert(column.fieldname.clone(), value);
    }
    let first = columns.first().filter(|c| {
        !matches!(
            c.fieldtype.as_str(),
            "Currency" | "Int" | "Float" | "Percent" | "Date" | "Datetime" | "Time"
        )
    });
    if let Some(first) = first {
        total.insert(first.fieldname.clone(), Value::from("Total"));
    }
    total
}

/// `frappe.desk.query_report.run`.
pub fn run(ctx: &mut Ctx<'_>, name: &str, filters: &Row) -> Result<ReportResult> {
    let report = find(ctx, name)?;
    check(ctx, &report)?;
    let mut out = (report.execute)(ctx, filters)?;
    out.result = filter_by_user_permissions(ctx, &out.columns, out.result)?;
    out.add_total_row = report.add_total_row && !out.skip_total_row && !out.result.is_empty();
    if out.add_total_row {
        let total = total_row(&out.columns, &out.result);
        out.result.push(total);
    }
    Ok(out)
}

pub(crate) fn csv_cell(value: &str) -> String {
    // Nilai yang bisa dibaca spreadsheet sebagai rumus diberi tanda kutip tunggal.
    let value = if value.starts_with(['=', '+', '-', '@']) && value.parse::<f64>().is_err() {
        format!("'{value}")
    } else {
        value.to_string()
    };
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value
    }
}

/// Baris judul dan data dalam CSV.
pub fn to_csv(columns: &[Column], rows: &[Row]) -> String {
    let line = |cells: Vec<String>| cells.join(",") + "\r\n";
    let mut out = line(columns.iter().map(|c| csv_cell(&c.label)).collect());
    for row in rows {
        out.push_str(&line(
            columns
                .iter()
                .map(|c| csv_cell(&text(row.get(&c.fieldname))))
                .collect(),
        ));
    }
    out
}

/// `export_query` (CSV): butuh permission `export` DocType acuan.
pub fn export_csv(ctx: &mut Ctx<'_>, name: &str, filters: &Row) -> Result<String> {
    let report = find(ctx, name)?;
    let meta: &DocType = ctx.doctype(report.ref_doctype)?;
    if !ctx.flags.ignore_permissions && !permissions::has_permission(ctx, &meta.name, Perm::Export, None)? {
        return Err(Error::PermissionDenied(format!(
            "You are not allowed to export {} doctype",
            meta.name
        )));
    }
    let out = run(ctx, name, filters)?;
    Ok(to_csv(&out.columns, &out.result))
}

/// Argumen `frappe.desk.query_report.run`.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_meta::serde", default)]
pub struct RunArgs {
    /// Nama laporan.
    pub report_name: String,
    /// Filter: objek atau teks JSON.
    pub filters: Option<Value>,
}

fn run_method(ctx: &mut Ctx<'_>, args: RunArgs) -> Result<ReportResult> {
    let filters = match args.filters {
        Some(Value::Object(m)) => m,
        Some(Value::String(s)) if !s.trim().is_empty() => serde_json::from_str(&s)?,
        _ => Row::new(),
    };
    run(ctx, &args.report_name, &filters)
}

/// Mendaftarkan `/api/method/frappe.desk.query_report.run`.
pub fn register(reg: &mut Registry) {
    reg.whitelist("frappe.desk.query_report.run", Method::new(run_method));
}
