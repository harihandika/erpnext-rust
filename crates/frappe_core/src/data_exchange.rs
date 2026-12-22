//! Impor dan ekspor data CSV per DocType (FRM-09-004, sebagian). Format kolom mengikuti template Data Import
//! Frappe: `ID`, label field induk, lalu `Label (Label Tabel)` untuk baris anak; baris lanjutan mengosongkan kolom
//! induk.
//!
//! Belum: Excel, memperbarui dokumen yang sudah ada, submit saat impor, pemetaan kolom manual, pratinjau dan log
//! Data Import, serta endpoint `/api/method`.

use frappe_meta::DocType;
use frappe_meta::serde_json::Value;

use crate::permissions::{self, Perm};
use crate::query::{Filter, ListQuery, get_list};
use crate::report::csv_cell;
use crate::resource::{create_doc, read_doc};
use crate::store::Row;
use crate::{Ctx, Error, Result};

/// Satu kolom CSV: field induk, atau field di tabel anak.
struct Column {
    table: Option<String>,
    field: String,
    header: String,
}

fn check(ctx: &mut Ctx<'_>, doctype: &str, ptype: Perm, verb: &str) -> Result<()> {
    if ctx.flags.ignore_permissions || permissions::has_permission(ctx, doctype, ptype, None)? {
        return Ok(());
    }
    Err(Error::PermissionDenied(format!(
        "You are not allowed to {verb} {doctype} doctype"
    )))
}

fn label(meta: &DocType, fieldname: &str) -> String {
    meta.fields
        .iter()
        .find(|f| f.fieldname == fieldname)
        .and_then(|f| f.label.clone())
        .unwrap_or_else(|| fieldname.to_string())
}

/// Semua kolom yang bisa dipakai: field bernilai induk dan field tiap tabel anak.
fn columns(ctx: &Ctx<'_>, meta: &DocType) -> Result<Vec<Column>> {
    let mut out = vec![Column {
        table: None,
        field: "name".into(),
        header: "ID".into(),
    }];
    for f in meta.value_fields().filter(|f| !f.is_virtual()) {
        out.push(Column {
            table: None,
            field: f.fieldname.clone(),
            header: label(meta, &f.fieldname),
        });
    }
    for (table, child) in meta.table_fields() {
        let child = ctx.doctype(child)?;
        let table_label = label(meta, &table.fieldname);
        for f in child.value_fields().filter(|f| !f.is_virtual()) {
            out.push(Column {
                table: Some(table.fieldname.clone()),
                field: f.fieldname.clone(),
                header: format!("{} ({table_label})", label(child, &f.fieldname)),
            });
        }
    }
    Ok(out)
}

/// Kolom menurut judul (`Label`) atau nama (`field`, `tabel.field`).
fn find<'c>(columns: &'c [Column], header: &str) -> Option<&'c Column> {
    columns.iter().find(|c| c.header == header).or_else(|| {
        columns.iter().find(|c| match &c.table {
            Some(table) => header == format!("{table}.{}", c.field),
            None => header == c.field,
        })
    })
}

fn cell(row: &Row, field: &str) -> String {
    match row.get(field) {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Bool(b)) => u8::from(*b).to_string(),
        Some(other) => other.to_string(),
    }
}

/// Ekspor dokumen yang cocok dengan `filters` (mengikuti permission baca dan `export`). `fields` memakai nama field
/// atau `tabel.field`; kosong = semua field induk.
pub fn export(ctx: &mut Ctx<'_>, doctype: &str, fields: &[&str], filters: Vec<Filter>) -> Result<String> {
    check(ctx, doctype, Perm::Export, "export")?;
    let meta = ctx.doctype(doctype)?;
    let all = columns(ctx, meta)?;
    let mut chosen: Vec<&Column> = vec![&all[0]];
    if fields.is_empty() {
        chosen.extend(all.iter().skip(1).filter(|c| c.table.is_none()));
    } else {
        for field in fields {
            let column = find(&all, field)
                .ok_or_else(|| Error::validation(format!("Unknown column {field} for {doctype}")))?;
            if column.field != "name" || column.table.is_some() {
                chosen.push(column);
            }
        }
    }
    let line = |cells: Vec<String>| cells.join(",") + "\r\n";
    let mut out = line(chosen.iter().map(|c| csv_cell(&c.header)).collect());
    let query = ListQuery {
        filters,
        order_by: Some("name asc".into()),
        ..ListQuery::default()
    };
    for found in get_list(ctx, doctype, &query)? {
        let doc = read_doc(ctx, doctype, &cell(&found, "name"))?;
        let children = |table: &str| -> Vec<Row> {
            doc.get(table)
                .and_then(Value::as_array)
                .map(|rows| rows.iter().filter_map(Value::as_object).cloned().collect())
                .unwrap_or_default()
        };
        let height = chosen
            .iter()
            .filter_map(|c| c.table.as_deref())
            .map(|t| children(t).len())
            .max()
            .unwrap_or(0)
            .max(1);
        for i in 0..height {
            let cells = chosen.iter().map(|c| match &c.table {
                Some(table) => children(table)
                    .get(i)
                    .map_or_else(String::new, |r| cell(r, &c.field)),
                None if i == 0 => cell(&doc, &c.field),
                None => String::new(),
            });
            out.push_str(&line(cells.map(|v| csv_cell(&v)).collect()));
        }
    }
    Ok(out)
}

/// Urai CSV (RFC 4180): tanda kutip, koma, dan baris baru di dalam nilai.
pub fn parse_csv(text: &str) -> Result<Vec<Vec<String>>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut value = String::new();
    let mut quoted = false;
    let mut chars = text.strip_prefix('\u{feff}').unwrap_or(text).chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                value.push('"');
            }
            '"' if quoted => quoted = false,
            '"' if value.is_empty() => quoted = true,
            ',' if !quoted => row.push(std::mem::take(&mut value)),
            '\r' if !quoted && chars.peek() == Some(&'\n') => {}
            '\n' if !quoted => {
                row.push(std::mem::take(&mut value));
                rows.push(std::mem::take(&mut row));
            }
            c => value.push(c),
        }
    }
    if quoted {
        return Err(Error::validation("Unterminated quoted value in CSV"));
    }
    if !value.is_empty() || !row.is_empty() {
        row.push(value);
        rows.push(row);
    }
    rows.retain(|r| r.iter().any(|v| !v.is_empty()));
    Ok(rows)
}

/// Hasil impor satu dokumen.
#[derive(Debug)]
pub struct Imported {
    /// Nomor baris CSV (judul = 1) tempat dokumen dimulai.
    pub row: usize,
    /// Nama dokumen baru, atau alasan gagalnya.
    pub result: Result<String>,
}

/// Sisipkan dokumen baru dari CSV. Tiap dokumen dalam transaksinya sendiri; yang gagal tidak menghentikan yang
/// lain. Butuh permission `import` (dan `allow_import` DocType); tiap dokumen tetap dicek permission `create`.
pub fn import(ctx: &mut Ctx<'_>, doctype: &str, csv: &str) -> Result<Vec<Imported>> {
    check(ctx, doctype, Perm::Import, "import")?;
    let meta = ctx.doctype(doctype)?;
    let all = columns(ctx, meta)?;
    let mut lines = parse_csv(csv)?.into_iter();
    let Some(header) = lines.next() else {
        return Err(Error::validation("Import file is empty"));
    };
    let chosen = header
        .iter()
        .map(|h| {
            find(&all, h.trim()).ok_or_else(|| Error::validation(format!("Unknown column {h} for {doctype}")))
        })
        .collect::<Result<Vec<&Column>>>()?;
    let mut documents: Vec<(usize, Row)> = Vec::new();
    for (i, line) in lines.enumerate() {
        let number = i + 2;
        let starts = chosen
            .iter()
            .zip(&line)
            .any(|(c, v)| c.table.is_none() && !v.is_empty());
        if starts || documents.is_empty() {
            documents.push((number, Row::new()));
        }
        let Some((_, doc)) = documents.last_mut() else {
            continue;
        };
        let mut children: Vec<(&str, Row)> = Vec::new();
        for (column, value) in chosen.iter().zip(&line) {
            if value.is_empty() {
                continue;
            }
            // kebalikan `csv_cell`
            let value = match value.strip_prefix('\'') {
                Some(rest) if rest.starts_with(['=', '+', '-', '@']) => rest,
                _ => value,
            };
            let value = Value::from(value);
            match &column.table {
                None => {
                    doc.insert(column.field.clone(), value);
                }
                Some(table) => match children.iter_mut().find(|(t, _)| t == table) {
                    Some((_, child)) => {
                        child.insert(column.field.clone(), value);
                    }
                    None => {
                        let mut child = Row::new();
                        child.insert(column.field.clone(), value);
                        children.push((table, child));
                    }
                },
            }
        }
        for (table, child) in children {
            let rows = doc
                .entry(table.to_string())
                .or_insert_with(|| Value::Array(Vec::new()));
            if let Value::Array(rows) = rows {
                rows.push(Value::Object(child));
            }
        }
    }
    Ok(documents
        .into_iter()
        .map(|(row, doc)| {
            let result = ctx
                .transaction(|ctx| create_doc(ctx, doctype, doc))
                .map(|created| cell(&created, "name"));
            Imported { row, result }
        })
        .collect())
}
