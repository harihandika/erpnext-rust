//! Laporan Serial No and Batch Traceability (STK-07-037): telusur mundur ke bahan baku dan penerimaannya, atau
//! maju ke barang jadi dan pengirimannya, lewat Serial and Batch Bundle dan entri Manufacture/Repack.

use std::collections::HashSet;

use frappe_core::meta::rust_decimal::prelude::ToPrimitive;
use frappe_core::meta::serde_json::Value;
use frappe_core::num::{cint, flt};
use frappe_core::report::{Column, Report, ReportResult};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result};

use super::inventory::{permitted, result};
use super::serial_batch::add_number_labels;
use super::{allowed_companies, column, filter, list, text};

pub const REPORT: Report = Report {
    name: "Serial No and Batch Traceability",
    ref_doctype: "Serial and Batch Bundle",
    roles: &[
        "System Manager",
        "Purchase User",
        "Purchase Manager",
        "Stock User",
        "Stock Manager",
        "Sales User",
        "Sales Manager",
    ],
    add_total_row: false,
    execute,
};

const BUNDLE: &str = "Serial and Batch Bundle";
const ENTRY: &str = "Serial and Batch Entry";

/// Kamus berurutan sisip, seperti dict Python yang dipakai sumbernya.
type Tree = Vec<(Vec<String>, Node)>;

#[derive(Debug, Clone, Default)]
struct Node {
    item_code: String,
    item_name: String,
    batch_no: String,
    serial_no: String,
    warehouse: String,
    qty: Option<f64>,
    doctype: String,
    name: String,
    posting: String,
    batch_expiry: String,
    warranty_expiry: String,
    amc_expiry: String,
    raw: Tree,
}

impl Node {
    /// Nomor yang ditelusuri: serial, atau batch.
    fn value(&self) -> &str {
        if self.serial_no.is_empty() {
            &self.batch_no
        } else {
            &self.serial_no
        }
    }
}

/// Satu entri bundle beserta kepala bundle-nya.
#[derive(Debug, Clone)]
struct Moved {
    bundle: Row,
    entry: Row,
}

impl Moved {
    fn node(&self) -> Node {
        Node {
            item_code: text(&self.bundle, "item_code").into(),
            item_name: text(&self.bundle, "item_name").into(),
            batch_no: text(&self.entry, "batch_no").into(),
            serial_no: text(&self.entry, "serial_no").into(),
            warehouse: text(&self.bundle, "warehouse").into(),
            qty: Some(num(&self.entry, "qty")),
            doctype: text(&self.bundle, "voucher_type").into(),
            name: text(&self.bundle, "voucher_no").into(),
            posting: text(&self.bundle, "posting_datetime").into(),
            ..Node::default()
        }
    }
}

/// Bahan baku satu baris (atau satu entri bundle-nya) pada entri produksi.
#[derive(Debug, Default)]
struct Material {
    item_code: String,
    item_name: String,
    detail: String,
    warehouse: String,
    reference: String,
    qty: f64,
    batch_no: String,
    serial_no: String,
    fg_batch_no: String,
    fg_serial_no: String,
}

struct Trace {
    /// `Serial No` atau `Batch`.
    doctype: &'static str,
    companies: Option<Vec<String>>,
    filters: Row,
    forward_path: HashSet<String>,
    backward_path: HashSet<String>,
}

fn num(row: &Row, key: &str) -> f64 {
    row.get(key).map_or(0.0, |v| flt(v).to_f64().unwrap_or(0.0))
}

fn key(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|p| (*p).to_string()).collect()
}

fn has(tree: &Tree, wanted: &[String]) -> bool {
    tree.iter().any(|(k, _)| k == wanted)
}

fn put(tree: &mut Tree, at: Vec<String>, node: Node) {
    match tree.iter_mut().find(|(k, _)| *k == at) {
        Some(slot) => slot.1 = node,
        None => tree.push((at, node)),
    }
}

fn record(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<Option<Row>> {
    if name.is_empty() || !ctx.registry.has(doctype) {
        return Ok(None);
    }
    store::get(ctx.store, doctype, name)
}

/// Baris anak satu parent, urut `idx`.
fn children(ctx: &mut Ctx<'_>, doctype: &str, parent: &str) -> Result<Vec<Row>> {
    let mut rows = ctx.store.find(doctype, &[("parent", Value::from(parent))])?;
    rows.sort_by_key(|r| r.get("idx").map_or(0, |v| cint(v, 0)));
    Ok(rows)
}

impl Trace {
    fn company_allowed(&self, row: &Row) -> bool {
        let company = text(row, "company");
        self.companies
            .as_ref()
            .is_none_or(|c| company.is_empty() || c.iter().any(|x| x == company))
    }

    /// Entri bundle (tidak dibatalkan) yang menyebut `value` sebagai serial atau batch, urut waktu posting.
    fn moves(&self, ctx: &mut Ctx<'_>, value: &str, direction: &str) -> Result<Vec<Moved>> {
        let mut entries = Vec::new();
        for field in ["serial_no", "batch_no"] {
            entries.extend(ctx.store.find(ENTRY, &[(field, Value::from(value))])?);
        }
        let mut seen = HashSet::new();
        let mut moves = Vec::new();
        for entry in entries {
            if !seen.insert(text(&entry, "name").to_string())
                || entry.get("docstatus").map_or(0, |v| cint(v, 0)) != 1
            {
                continue;
            }
            let Some(bundle) = record(ctx, BUNDLE, text(&entry, "parent"))? else {
                continue;
            };
            if num(&bundle, "is_cancelled") != 0.0
                || text(&bundle, "type_of_transaction") != direction
                || !self.company_allowed(&bundle)
            {
                continue;
            }
            moves.push(Moved { bundle, entry });
        }
        moves.sort_by(|a, b| text(&a.bundle, "posting_datetime").cmp(text(&b.bundle, "posting_datetime")));
        Ok(moves)
    }

    /// Dokumen Serial No/Batch sebagai simpul (voucher pembuatnya).
    fn master(&self, row: &Row) -> Node {
        let mut node = Node {
            item_name: text(row, "item_name").into(),
            doctype: text(row, "reference_doctype").into(),
            name: text(row, "reference_name").into(),
            ..Node::default()
        };
        if self.doctype == "Batch" {
            node.item_code = text(row, "item").into();
            node.batch_no = text(row, "name").into();
            node.batch_expiry = text(row, "expiry_date").into();
        } else {
            node.item_code = text(row, "item_code").into();
            node.serial_no = text(row, "name").into();
            node.warranty_expiry = text(row, "warranty_expiry_date").into();
            node.amc_expiry = text(row, "amc_expiry_date").into();
        }
        node
    }

    /// Serial No/Batch yang dipilih filter.
    fn selected(&self, ctx: &mut Ctx<'_>) -> Result<Vec<Node>> {
        let batches = list(&self.filters, "batches");
        let serials = list(&self.filters, "serial_nos");
        let item = filter(&self.filters, "item_code").unwrap_or("").to_string();
        let item_field = if self.doctype == "Batch" {
            "item"
        } else {
            "item_code"
        };
        let number_field = if self.doctype == "Batch" {
            "batch_id"
        } else {
            "serial_no"
        };
        let items = permitted(ctx, "Item")?;
        let mut rows = ctx.store.find(self.doctype, &[])?;
        rows.retain(|r| {
            let name = text(r, "name");
            let chosen = if !batches.is_empty() {
                let own = if self.doctype == "Batch" {
                    name
                } else {
                    text(r, "batch_no")
                };
                batches.iter().any(|b| b == own)
            } else {
                serials.is_empty() || serials.iter().any(|s| s == name)
            };
            let code = text(r, item_field);
            chosen
                && (item.is_empty() || code == item)
                && items.as_ref().is_none_or(|i| i.iter().any(|x| x == code))
        });
        rows.sort_by(|a, b| {
            (text(a, number_field), text(a, item_field)).cmp(&(text(b, number_field), text(b, item_field)))
        });
        let mut nodes = Vec::new();
        for row in rows {
            let node = self.master(&row);
            // voucher pembuat milik company lain disembunyikan
            if let Some(voucher) = record(ctx, &node.doctype, &node.name)? {
                if !self.company_allowed(&voucher) {
                    continue;
                }
            }
            nodes.push(node);
        }
        Ok(nodes)
    }

    /// Entri Manufacture/Repack yang memproduksi `value`.
    fn production_entries(&self, ctx: &mut Ctx<'_>, value: &str) -> Result<Vec<String>> {
        let mut entries: Vec<String> = Vec::new();
        for moved in self.moves(ctx, value, "Inward")? {
            let voucher = text(&moved.bundle, "voucher_no").to_string();
            if text(&moved.bundle, "voucher_type") != "Stock Entry" || entries.contains(&voucher) {
                continue;
            }
            if self.production(ctx, &voucher)?.is_some() {
                entries.push(voucher);
            }
        }
        Ok(entries)
    }

    /// Stock Entry bila tujuannya Manufacture atau Repack.
    fn production(&self, ctx: &mut Ctx<'_>, name: &str) -> Result<Option<Row>> {
        Ok(record(ctx, "Stock Entry", name)?
            .filter(|e| matches!(text(e, "purpose"), "Manufacture" | "Repack")))
    }

    fn split_by_production(&self, ctx: &mut Ctx<'_>, node: Node) -> Result<Vec<Node>> {
        let entries = self.production_entries(ctx, node.value())?;
        if entries.is_empty() {
            return Ok(vec![node]);
        }
        Ok(entries
            .into_iter()
            .map(|name| Node {
                doctype: "Stock Entry".into(),
                name,
                ..node.clone()
            })
            .collect())
    }

    /// Qty, gudang, dan waktu nomor itu di voucher asal simpul (`get_data_from_sabb`).
    fn fill_from_bundle(&self, ctx: &mut Ctx<'_>, node: &mut Node) -> Result<()> {
        let filters = [
            ("voucher_type", Value::from(node.doctype.as_str())),
            ("voucher_no", Value::from(node.name.as_str())),
        ];
        let (field, wanted) = if node.batch_no.is_empty() {
            ("serial_no", node.serial_no.clone())
        } else {
            ("batch_no", node.batch_no.clone())
        };
        let mut total = 0.0;
        let mut first = None;
        for bundle in ctx.store.find(BUNDLE, &filters)? {
            if num(&bundle, "is_cancelled") != 0.0 || !self.company_allowed(&bundle) {
                continue;
            }
            for entry in children(ctx, ENTRY, text(&bundle, "name"))? {
                if text(&entry, field) != wanted || entry.get("docstatus").map_or(0, |v| cint(v, 0)) != 1 {
                    continue;
                }
                total += num(&entry, "qty");
                first.get_or_insert_with(|| {
                    (
                        text(&bundle, "warehouse").to_string(),
                        text(&bundle, "posting_datetime").to_string(),
                    )
                });
            }
        }
        if let Some((warehouse, posting)) = first {
            node.warehouse = warehouse;
            node.posting = posting;
            node.qty = Some(total);
        }
        Ok(())
    }

    fn set_backward(&mut self, ctx: &mut Ctx<'_>, node: &mut Node, qty: f64) -> Result<()> {
        if qty != 0.0 {
            node.qty = Some(qty);
        }
        let name = node.name.clone();
        let added = self.backward_path.insert(name.clone());
        let mut outcome = Ok(());
        for material in self.materials(ctx, node)? {
            outcome = self.add_material(ctx, node, &material);
            if outcome.is_err() {
                break;
            }
        }
        if added {
            self.backward_path.remove(&name);
        }
        outcome
    }

    /// Bahan baku entri produksi simpul (`get_materials`).
    fn materials(&self, ctx: &mut Ctx<'_>, node: &Node) -> Result<Vec<Material>> {
        let Some(entry) = self.production(ctx, &node.name)? else {
            return Ok(Vec::new());
        };
        if num(&entry, "docstatus") != 1.0 || !self.company_allowed(&entry) {
            return Ok(Vec::new());
        }
        let completed = num(&entry, "fg_completed_qty");
        let fg_qty = node.qty.unwrap_or(0.0);
        let mut materials = Vec::new();
        for row in children(ctx, "Stock Entry Detail", &node.name)? {
            if text(&row, "s_warehouse").is_empty() {
                continue;
            }
            let bundle = text(&row, "serial_and_batch_bundle");
            let mut lines = if bundle.is_empty() {
                Vec::new()
            } else {
                children(ctx, ENTRY, bundle)?
            };
            lines.retain(|l| l.get("docstatus").map_or(0, |v| cint(v, 0)) == 1);
            let lines: Vec<Option<Row>> = if lines.is_empty() {
                vec![None]
            } else {
                lines.into_iter().map(Some).collect()
            };
            for line in lines {
                let line = line.unwrap_or_default();
                let mut material = Material {
                    item_code: text(&row, "item_code").into(),
                    item_name: text(&row, "item_name").into(),
                    detail: text(&row, "name").into(),
                    warehouse: text(&row, "s_warehouse").into(),
                    reference: node.name.clone(),
                    batch_no: text(&line, "batch_no").into(),
                    serial_no: text(&line, "serial_no").into(),
                    fg_batch_no: text(&line, "fg_batch_no").into(),
                    fg_serial_no: text(&line, "fg_serial_no").into(),
                    ..Material::default()
                };
                let quantity = num(&line, "qty").abs();
                material.qty = if !material.serial_no.is_empty() || !material.fg_serial_no.is_empty() {
                    quantity
                } else if !material.fg_batch_no.is_empty() {
                    let mapped = self.mapped_batch_qty(ctx, &material)?;
                    if fg_qty != 0.0 && mapped != 0.0 {
                        quantity * (fg_qty / mapped)
                    } else {
                        quantity
                    }
                } else {
                    let ratio = if fg_qty == 0.0 {
                        1.0
                    } else {
                        fg_qty / if completed != 0.0 { completed } else { fg_qty }
                    };
                    if material.batch_no.is_empty() {
                        num(&row, "qty") * ratio
                    } else {
                        quantity * ratio
                    }
                };
                materials.push(material);
            }
        }
        Ok(materials)
    }

    /// Entri barang jadi yang dipetakan ke bahan baku `item` (`get_mapped_fg_entries`): (baris, serial, batch, qty).
    fn mapped_entries(
        &self,
        ctx: &mut Ctx<'_>,
        entry: &str,
        item: &str,
    ) -> Result<Vec<(String, String, String, f64)>> {
        let rows = children(ctx, "Stock Entry Detail", entry)?;
        let (mut serials, mut batches) = (HashSet::new(), HashSet::new());
        for row in rows
            .iter()
            .filter(|r| text(r, "item_code") == item && num(r, "is_finished_item") == 0.0)
        {
            for line in children(ctx, ENTRY, text(row, "serial_and_batch_bundle"))? {
                let serial = text(&line, "fg_serial_no");
                if !serial.is_empty() {
                    serials.insert(serial.to_string());
                }
                let batch = text(&line, "fg_batch_no");
                if !batch.is_empty() {
                    batches.insert(batch.to_string());
                }
            }
        }
        let mut mapped = Vec::new();
        if serials.is_empty() && batches.is_empty() {
            return Ok(mapped);
        }
        for row in rows.iter().filter(|r| num(r, "is_finished_item") != 0.0) {
            for line in children(ctx, ENTRY, text(row, "serial_and_batch_bundle"))? {
                let serial = text(&line, "serial_no");
                let batch = text(&line, "batch_no");
                let matched = if serial.is_empty() {
                    batches.contains(batch)
                } else {
                    serials.contains(serial)
                };
                if matched {
                    mapped.push((
                        text(row, "name").to_string(),
                        serial.to_string(),
                        batch.to_string(),
                        num(&line, "qty"),
                    ));
                }
            }
        }
        Ok(mapped)
    }

    fn mapped_batch_qty(&self, ctx: &mut Ctx<'_>, material: &Material) -> Result<f64> {
        if !material.fg_serial_no.is_empty() {
            return Ok(0.0);
        }
        Ok(self
            .mapped_entries(ctx, &material.reference, &material.item_code)?
            .iter()
            .filter(|(_, serial, batch, _)| serial.is_empty() && *batch == material.fg_batch_no)
            .map(|(_, _, _, qty)| qty.abs())
            .sum())
    }

    fn add_material(&mut self, ctx: &mut Ctx<'_>, node: &mut Node, material: &Material) -> Result<()> {
        if !material.fg_serial_no.is_empty() && material.fg_serial_no != node.serial_no {
            return Ok(());
        }
        if !material.fg_batch_no.is_empty() && material.fg_batch_no != node.batch_no {
            return Ok(());
        }
        let value = if material.serial_no.is_empty() {
            &material.batch_no
        } else {
            &material.serial_no
        };
        if value.is_empty() {
            let at = key(&[&material.item_code, &material.detail]);
            if !has(&node.raw, &at) {
                let leaf = Node {
                    item_code: material.item_code.clone(),
                    item_name: material.item_name.clone(),
                    qty: Some(material.qty),
                    warehouse: material.warehouse.clone(),
                    ..Node::default()
                };
                node.raw.push((at, leaf));
            }
            return Ok(());
        }
        let at = key(&[&material.item_code, &material.reference, &material.detail, value]);
        if !has(&node.raw, &at) {
            for (i, source) in self.component_sources(ctx, value)?.into_iter().enumerate() {
                let mut own = at.clone();
                if i > 0 {
                    own.push(source.name.clone());
                }
                put(&mut node.raw, own, source);
            }
        }
        let produced: f64 = node
            .raw
            .iter()
            .filter(|(k, _)| k.starts_with(&at))
            .map(|(_, n)| n.qty.unwrap_or(0.0).abs())
            .sum();
        let count = node.raw.iter().filter(|(k, _)| k.starts_with(&at)).count();
        for (_, source) in node.raw.iter_mut().filter(|(k, _)| k.starts_with(&at)) {
            let share = if produced == 0.0 {
                1.0 / count as f64
            } else {
                source.qty.unwrap_or(0.0).abs() / produced
            };
            self.set_backward(ctx, source, material.qty * share)?;
        }
        Ok(())
    }

    /// Sumber satu komponen: voucher pembuatnya, atau entri masuk terakhirnya.
    fn component_sources(&self, ctx: &mut Ctx<'_>, value: &str) -> Result<Vec<Node>> {
        let details = match record(ctx, self.doctype, value)? {
            Some(row) => Some(self.master(&row)),
            None => self.moves(ctx, value, "Inward")?.last().map(Moved::node),
        };
        let Some(details) = details else {
            return Ok(Vec::new());
        };
        let mut sources = self.split_by_production(ctx, details.clone())?;
        sources.retain(|s| !self.backward_path.contains(&s.name));
        if sources.is_empty() && !self.backward_path.contains(&details.name) {
            sources = vec![details];
        }
        for source in &mut sources {
            self.fill_from_bundle(ctx, source)?;
        }
        Ok(sources)
    }

    fn set_forward(&mut self, ctx: &mut Ctx<'_>, value: &str, tree: &mut Tree) -> Result<()> {
        if !self.forward_path.insert(value.to_string()) {
            return Ok(());
        }
        let mut outcome = Ok(());
        for moved in self.moves(ctx, value, "Outward")? {
            let row = moved.node();
            outcome = if row.doctype == "Stock Entry" {
                self.add_produced(ctx, row, &moved, tree)
            } else {
                let at = key(&[&row.item_code, &row.name, &row.serial_no, &row.batch_no]);
                if !has(tree, &at) {
                    tree.push((at, row));
                }
                Ok(())
            };
            if outcome.is_err() {
                break;
            }
        }
        self.forward_path.remove(value);
        outcome
    }

    /// Bahan baku yang keluar lewat entri produksi: simpul barang jadinya, lalu telusuri terus.
    fn add_produced(&mut self, ctx: &mut Ctx<'_>, row: Node, moved: &Moved, tree: &mut Tree) -> Result<()> {
        if self.production(ctx, &row.name)?.is_none() {
            return Ok(());
        }
        let lines = children(ctx, "Stock Entry Detail", &row.name)?;
        let mut finished = lines.iter().filter(|r| num(r, "is_finished_item") != 0.0);
        let Some(mut fg) = finished.next() else {
            return Ok(());
        };
        let mapped = self.mapped_entries(ctx, &row.name, &row.item_code)?;
        let fg_serial = text(&moved.entry, "fg_serial_no").to_string();
        let fg_batch = text(&moved.entry, "fg_batch_no").to_string();
        let fg_value = if fg_serial.is_empty() {
            fg_batch.clone()
        } else {
            fg_serial.clone()
        };
        let of_value: Vec<_> = mapped
            .iter()
            .filter(|(_, serial, batch, _)| {
                (!fg_serial.is_empty() && *serial == fg_serial)
                    || (!fg_batch.is_empty() && *batch == fg_batch)
            })
            .collect();
        if let Some((detail, _, _, _)) = of_value.first().filter(|_| !fg_value.is_empty()) {
            if let Some(own) = lines.iter().find(|r| text(r, "name") == detail) {
                fg = own;
            }
        }
        let raw_key = key(&[&row.item_code, &row.name, &row.serial_no, &row.batch_no]);
        let at = key(&[text(fg, "item_code"), &row.name, &fg_value]);
        if let Some((_, node)) = tree.iter_mut().find(|(k, _)| *k == at) {
            put(&mut node.raw, raw_key, row);
            return Ok(());
        }
        let bundle = text(fg, "serial_and_batch_bundle");
        let held = if bundle.is_empty() {
            Vec::new()
        } else {
            children(ctx, ENTRY, bundle)?
        };
        // bundle berisi beberapa nomor tidak bisa dipastikan ke salah satunya
        let only = |field: &str| {
            let values: HashSet<&str> = held.iter().map(|l| text(l, field)).collect();
            match values.iter().next() {
                Some(v) if values.len() == 1 => (*v).to_string(),
                _ => String::new(),
            }
        };
        let (mut serial_no, mut batch_no) = (only("serial_no"), only("batch_no"));
        let mut qty = num(fg, "qty");
        if !fg_value.is_empty() {
            (serial_no, batch_no) = (fg_serial, fg_batch);
            let total: f64 = of_value.iter().map(|(_, _, _, q)| q.abs()).sum();
            if total != 0.0 {
                qty = total;
            }
        } else if !mapped.is_empty() {
            (serial_no, batch_no) = (String::new(), String::new());
            qty -= mapped
                .iter()
                .filter(|(detail, _, _, _)| detail == text(fg, "name"))
                .map(|(_, _, _, q)| q.abs())
                .sum::<f64>();
        }
        let mut node = Node {
            item_code: text(fg, "item_code").into(),
            item_name: text(fg, "item_name").into(),
            serial_no,
            batch_no,
            warehouse: text(fg, "t_warehouse").into(),
            qty: Some(qty),
            doctype: "Stock Entry".into(),
            name: row.name.clone(),
            posting: row.posting.clone(),
            raw: vec![(raw_key, row)],
            ..Node::default()
        };
        let next = node.value().to_string();
        if !next.is_empty() {
            self.set_forward(ctx, &next, &mut node.raw)?;
        }
        tree.push((at, node));
        Ok(())
    }
}

fn or_null(value: &str) -> Value {
    if value.is_empty() {
        Value::Null
    } else {
        Value::from(value)
    }
}

/// Simpul dan turunannya menjadi baris laporan; akar dipisahkan baris kosong.
fn flatten(ctx: &mut Ctx<'_>, tree: &Tree, direction: &str, indent: u32, rows: &mut Vec<Row>) -> Result<()> {
    for (_, node) in tree {
        let mut row = Row::new();
        for (field, value) in [
            ("item_code", &node.item_code),
            ("batch_no", &node.batch_no),
            ("serial_no", &node.serial_no),
            ("warehouse", &node.warehouse),
            ("reference_doctype", &node.doctype),
            ("reference_name", &node.name),
            ("item_name", &node.item_name),
            ("posting_datetime", &node.posting),
            ("batch_expiry_date", &node.batch_expiry),
            ("warranty_expiry_date", &node.warranty_expiry),
            ("amc_expiry_date", &node.amc_expiry),
        ] {
            row.insert(field.into(), or_null(value));
        }
        row.insert("qty".into(), node.qty.map_or(Value::Null, Value::from));
        row.insert("indent".into(), Value::from(indent));
        row.insert("direction".into(), Value::from(direction));
        let party = match node.doctype.as_str() {
            "Purchase Receipt" => Some("supplier"),
            "Stock Entry" => Some("work_order"),
            "Delivery Note" => Some("customer"),
            _ => None,
        };
        if let Some(field) = party {
            let voucher = record(ctx, &node.doctype, &node.name)?.unwrap_or_default();
            row.insert(field.into(), or_null(text(&voucher, field)));
        }
        if !rows.is_empty() && indent == 0 {
            rows.push(Row::new());
        }
        rows.push(row);
        flatten(ctx, &node.raw, direction, indent + 1, rows)?;
    }
    Ok(())
}

fn columns(has_serial: bool, has_batch: bool, backward: bool) -> Vec<Column> {
    let mut columns = vec![
        column("item_code", "Item Code", "Link", Some("Item"), 180),
        column("item_name", "Item Name", "Data", None, 120),
    ];
    if has_serial {
        columns.push(column("serial_no", "Serial No", "Link", Some("Serial No"), 120));
    }
    if has_batch {
        columns.push(column("batch_no", "Batch No", "Link", Some("Batch"), 120));
        columns.push(column(
            "batch_expiry_date",
            "Batch Expiry Date",
            "Date",
            None,
            150,
        ));
    }
    columns.extend([
        column("qty", "Quantity", "Float", None, 90),
        column("reference_doctype", "Voucher Type", "Link", Some("DocType"), 130),
        column(
            "reference_name",
            "Source Document No",
            "Dynamic Link",
            Some("reference_doctype"),
            200,
        ),
        column("warehouse", "Warehouse", "Link", Some("Warehouse"), 120),
        column("posting_datetime", "Posting Datetime", "Datetime", None, 120),
        column("work_order", "Work Order", "Link", Some("Work Order"), 160),
    ]);
    columns.push(if backward {
        column("supplier", "Supplier", "Link", Some("Supplier"), 150)
    } else {
        column("customer", "Customer", "Link", Some("Customer"), 150)
    });
    if has_serial {
        columns.push(column(
            "warranty_expiry_date",
            "Warranty Expiry (Serial)",
            "Date",
            None,
            200,
        ));
        columns.push(column(
            "amc_expiry_date",
            "AMC Expiry (Serial)",
            "Date",
            None,
            160,
        ));
    }
    columns
}

fn execute(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let item_code = filter(filters, "item_code").unwrap_or("").to_string();
    let serials = list(filters, "serial_nos");
    if item_code.is_empty() && serials.is_empty() && list(filters, "batches").is_empty() {
        return Err(Error::validation(
            "Please select at least one filter: Item Code, Batch, or Serial No.",
        ));
    }
    let item = record(ctx, "Item", &item_code)?.unwrap_or_default();
    let doctype = if num(&item, "has_serial_no") != 0.0 || (item_code.is_empty() && !serials.is_empty()) {
        "Serial No"
    } else {
        "Batch"
    };
    let mut trace = Trace {
        doctype,
        companies: allowed_companies(ctx, BUNDLE)?,
        filters: filters.clone(),
        forward_path: HashSet::new(),
        backward_path: HashSet::new(),
    };
    let direction = filter(filters, "traceability_direction").unwrap_or("");
    let mut rows = Vec::new();
    if matches!(direction, "Backward" | "Both") {
        let mut source: Tree = Vec::new();
        for node in trace.selected(ctx)? {
            for mut part in trace.split_by_production(ctx, node)? {
                let value = part.value().to_string();
                let mut at = key(&[&part.item_code, &part.name]);
                if !value.is_empty() {
                    at.push(value);
                }
                trace.fill_from_bundle(ctx, &mut part)?;
                if !has(&source, &at) {
                    source.push((at, part));
                }
            }
        }
        for (_, node) in &mut source {
            if node.doctype == "Stock Entry" {
                trace.set_backward(ctx, node, 0.0)?;
            }
        }
        flatten(ctx, &source, "Backward", 0, &mut rows)?;
    }
    if matches!(direction, "Forward" | "Both") {
        let mut tree: Tree = Vec::new();
        for node in trace.selected(ctx)? {
            trace.set_forward(ctx, node.value(), &mut tree)?;
        }
        flatten(ctx, &tree, "Forward", 0, &mut rows)?;
    }
    let filled = |field: &str| rows.iter().any(|r| !text(r, field).is_empty());
    let mut columns = columns(filled("serial_no"), filled("batch_no"), direction == "Backward");
    add_number_labels(
        ctx,
        &mut columns,
        &mut rows,
        &[
            ("serial_no", "Serial No", "serial_no", false),
            ("batch_no", "Batch", "batch_id", false),
        ],
    )?;
    Ok(result(columns, rows))
}
