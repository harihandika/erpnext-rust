//! Custom Field dan Property Setter (FRM-02-004): perubahan DocType saat runtime. Port dari
//! `frappe/model/meta.py` (`add_custom_fields`, `apply_property_setters`, `sort_fields`) dan controller kedua
//! DocType itu.
//!
//! [`apply`] menghasilkan salinan [`Registry`] yang metadatanya sudah disesuaikan; dipanggil per tick scheduler dan,
//! lewat [`Cache`], per permintaan HTTP (paling lambat [`CACHE_TTL`] untuk perubahan dari Python). Nilai
//! custom field ada di `extra` struct hasil codegen.
//!
//! Belum: Custom DocPerm, DocType Link/Action/State, DocType Layout, dan app yang dinonaktifkan.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use frappe_meta::serde_json::{self, Value};
use frappe_meta::{DocField, DocType, DocTypeInfo};

use crate::context::{Ctx, Registry};
use crate::doctypes::{CustomField, PropertySetter};
use crate::document::{self, Controller};
use crate::store::{self, Row, Store};
use crate::{Error, Result};

/// JSON DocType Custom Field dan Property Setter, untuk server yang hanya perlu membaca penyesuaian (tanpa
/// controller dan tanpa DocType bawaan lain).
pub const DOCTYPE_JSON: &[&str] = &[
    include_str!("../doctypes/custom_field.json"),
    include_str!("../doctypes/property_setter.json"),
];

/// Penanda field yang berasal dari Custom Field (`is_custom_field`).
const CUSTOM: &str = "is_custom_field";

fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

fn is_custom(f: &DocField) -> bool {
    f.extra.contains_key(CUSTOM)
}

fn custom_field(row: &Row) -> Result<DocField> {
    let mut row = row.clone();
    row.retain(|_, v| !v.is_null());
    for standard in [
        "name",
        "owner",
        "creation",
        "modified",
        "modified_by",
        "docstatus",
        "idx",
        "dt",
    ] {
        row.remove(standard);
    }
    row.insert(CUSTOM.into(), Value::from(1));
    Ok(serde_json::from_value(Value::Object(row))?)
}

/// `cast(property_type, value)`: nilai Property Setter disimpan sebagai teks.
fn cast(property_type: &str, value: &str) -> Value {
    let raw = Value::from(value);
    match property_type {
        "Check" => Value::from(i64::from(
            matches!(value.trim().to_ascii_lowercase().as_str(), "true" | "yes" | "on")
                || crate::num::cint(&raw, 0) != 0,
        )),
        "Int" => Value::from(crate::num::cint(&raw, 0)),
        _ => raw,
    }
}

/// Mengganti satu properti lewat bentuk JSON, sehingga berlaku untuk properti apa pun.
fn set_property<T>(target: &mut T, property: &str, value: Value) -> Result<()>
where
    T: frappe_meta::serde::Serialize + frappe_meta::serde::de::DeserializeOwned,
{
    let Value::Object(mut json) = serde_json::to_value(&*target)? else {
        return Ok(());
    };
    json.insert(property.to_string(), value);
    *target = serde_json::from_value(Value::Object(json))?;
    Ok(())
}

/// Urutan field (`sort_fields`): `field_order` bila ada, lalu custom field sesudah `insert_after`; tanpa
/// `insert_after` di paling atas, `insert_after` yang tidak dikenal di paling bawah.
fn sort_fields(dt: &mut DocType) {
    let declared: Vec<String> = dt.fields.iter().map(|f| f.fieldname.clone()).collect();
    let field_order: Vec<String> = dt
        .extra
        .get("field_order")
        .and_then(|v| match v {
            Value::String(s) => serde_json::from_str(s).ok(),
            _ => None,
        })
        .unwrap_or_default();
    let mut order: Vec<String> = field_order.into_iter().filter(|n| declared.contains(n)).collect();
    let mut pending: Vec<(String, String)> = Vec::new();
    let mut top = 0;
    for (i, f) in dt.fields.iter().enumerate() {
        if order.contains(&f.fieldname) {
            continue;
        }
        let after = f
            .extra
            .get("insert_after")
            .and_then(Value::as_str)
            .filter(|a| !a.is_empty());
        match after {
            Some(after) if is_custom(f) => pending.push((after.to_string(), f.fieldname.clone())),
            None if is_custom(f) => {
                order.insert(top, f.fieldname.clone());
                top += 1;
            }
            _ => {
                // Field standar: tetap di urutan aslinya, sesudah field sebelumnya.
                let at = declared[..i]
                    .iter()
                    .rev()
                    .find_map(|p| order.iter().position(|o| o == p))
                    .map_or(top, |p| p + 1);
                order.insert(at, f.fieldname.clone());
            }
        }
    }
    while let Some(i) = pending.iter().position(|(after, _)| order.contains(after)) {
        let after = pending[i].0.clone();
        let mut at = order.iter().position(|o| *o == after).unwrap_or(order.len());
        let (group, rest): (Vec<_>, Vec<_>) = pending.into_iter().partition(|(a, _)| *a == after);
        pending = rest;
        for (_, name) in group {
            at += 1;
            order.insert(at.min(order.len()), name);
        }
    }
    order.extend(pending.into_iter().map(|(_, n)| n));
    let position: BTreeMap<&str, usize> = order.iter().enumerate().map(|(i, n)| (n.as_str(), i)).collect();
    dt.fields
        .sort_by_key(|f| position.get(f.fieldname.as_str()).copied().unwrap_or(usize::MAX));
}

fn customize(base: &DocType, fields: &[Row], setters: &[Row]) -> Result<DocType> {
    let mut dt = base.clone();
    dt.fields.retain(|f| !is_custom(f));
    let mut fields: Vec<&Row> = fields.iter().collect();
    fields.sort_by_key(|r| r.get("idx").and_then(Value::as_i64).unwrap_or(0));
    for row in fields {
        let field = custom_field(row)?;
        if !dt.fields.iter().any(|f| f.fieldname == field.fieldname) {
            dt.fields.push(field);
        }
    }
    for ps in setters {
        let property = text(ps, "property");
        let value = cast(text(ps, "property_type"), text(ps, "value"));
        match text(ps, "doctype_or_field") {
            "DocType" => set_property(&mut dt, property, value)?,
            "DocField" => {
                let name = text(ps, "field_name");
                if let Some(f) = dt.fields.iter_mut().find(|f| f.fieldname == name) {
                    set_property(f, property, value)?;
                }
            }
            _ => {}
        }
    }
    sort_fields(&mut dt);
    Ok(dt)
}

fn rows_by_doctype(store: &mut dyn Store, table: &str, key: &str) -> Result<BTreeMap<String, Vec<Row>>> {
    let mut out: BTreeMap<String, Vec<Row>> = BTreeMap::new();
    for row in store.find(table, &[])? {
        out.entry(text(&row, key).to_string()).or_default().push(row);
    }
    Ok(out)
}

/// Registri dengan Custom Field dan Property Setter dari database; `None` bila tidak ada penyesuaian untuk
/// DocType terdaftar (pakai `registry` apa adanya).
pub fn apply(store: &mut dyn Store, registry: &Registry) -> Result<Option<Registry>> {
    if !registry.has(CustomField::DOCTYPE) || !registry.has(PropertySetter::DOCTYPE) {
        return Ok(None);
    }
    let mut fields = rows_by_doctype(store, CustomField::DOCTYPE, "dt")?;
    let mut setters = rows_by_doctype(store, PropertySetter::DOCTYPE, "doc_type")?;
    fields.retain(|dt, _| registry.has(dt));
    setters.retain(|dt, _| registry.has(dt));
    let mut names: Vec<String> = fields.keys().chain(setters.keys()).cloned().collect();
    names.sort();
    names.dedup();
    if names.is_empty() {
        return Ok(None);
    }
    let mut out = registry.clone();
    for name in names {
        let empty = Vec::new();
        let dt = customize(
            registry.get(&name)?,
            fields.get(&name).unwrap_or(&empty),
            setters.get(&name).unwrap_or(&empty),
        )?;
        out.add(dt);
    }
    Ok(Some(out))
}

/// Penyesuaian sudah berubah lewat Rust sejak cache terakhir dibuat bila angka ini berbeda.
static EPOCH: AtomicU64 = AtomicU64::new(0);

/// Umur [`Cache`]. Perubahan dari luar proses (Python, `bench migrate`) terlihat paling lambat sebesar ini;
/// perubahan lewat Rust terlihat segera setelah commit.
pub const CACHE_TTL: Duration = Duration::from_secs(10);

fn bump() {
    EPOCH.fetch_add(1, Ordering::SeqCst);
}

/// Hasil [`apply`] yang dipakai ulang antarpermintaan. Tanpa cache, tiap permintaan membaca seluruh Custom Field dan
/// Property Setter lalu menyalin registri (profil bench 25 Des: 31 dari 45 ms per permintaan).
#[derive(Default)]
pub struct Cache {
    slot: Mutex<Option<Cached>>,
}

/// Satu hasil [`apply`] beserta kapan dan pada [`EPOCH`] berapa dibuat.
struct Cached {
    at: Instant,
    epoch: u64,
    found: Option<Arc<Registry>>,
}

impl std::fmt::Debug for Cache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cache").finish_non_exhaustive()
    }
}

impl Cache {
    /// [`apply`] dengan hasil yang disimpan [`CACHE_TTL`] dan dibuang saat Custom Field atau Property Setter
    /// berubah lewat Rust.
    pub fn get(&self, store: &mut dyn Store, registry: &Registry) -> Result<Option<Arc<Registry>>> {
        let epoch = EPOCH.load(Ordering::SeqCst);
        let cached = self
            .slot
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .filter(|c| c.epoch == epoch && c.at.elapsed() < CACHE_TTL)
            .map(|c| c.found.clone());
        if let Some(found) = cached {
            return Ok(found);
        }
        let found = apply(store, registry)?.map(Arc::new);
        *self.slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(Cached {
            at: Instant::now(),
            epoch,
            found: found.clone(),
        });
        Ok(found)
    }
}

/// `frappe.db.updatedb(doctype)`: kolom tabel mengikuti metadata terbaru.
fn update_db(ctx: &mut Ctx<'_>, doctype: &str) -> Result<()> {
    // Sebelum dan sesudah commit: permintaan lain tidak boleh menyimpan hasil lama dengan nomor baru.
    bump();
    ctx.after_commit(bump);
    let Ok(base) = ctx.registry.get(doctype) else {
        return Ok(());
    };
    let by = |row_key: &str, table: &str, ctx: &mut Ctx<'_>| {
        ctx.store.find(table, &[(row_key, Value::from(doctype))])
    };
    let fields = by("dt", CustomField::DOCTYPE, ctx)?;
    let setters = by("doc_type", PropertySetter::DOCTYPE, ctx)?;
    let dt = customize(base, &fields, &setters)?;
    ctx.store.sync_doctype(&dt)
}

const RESTRICTED: &[&str] = &[
    "name",
    "parent",
    "creation",
    "modified",
    "modified_by",
    "parentfield",
    "parenttype",
    "file_list",
    "flags",
    "docstatus",
];

/// `ALLOWED_FIELDTYPE_CHANGE` di `customize_form.py`.
const ALLOWED_FIELDTYPE_CHANGE: &[&[&str]] = &[
    &["Currency", "Float", "Percent"],
    &["Small Text", "Data"],
    &["Text", "Data"],
    &["Text", "Text Editor", "Code", "Signature", "HTML Editor"],
    &["Data", "Select"],
    &["Text", "Small Text", "JSON"],
    &["Text", "Data", "Barcode"],
    &["Code", "Geolocation"],
    &["Table", "Table MultiSelect"],
];

impl CustomField {
    /// `set_fieldname`: dari label bila kosong, huruf kecil, dan tidak boleh sama dengan kolom standar.
    fn set_fieldname(&mut self) -> Result<String> {
        let mut name = self.fieldname.clone().unwrap_or_default();
        if name.is_empty() {
            let Some(label) = self.label.as_deref().filter(|l| !l.is_empty()) else {
                return Err(Error::validation("Label is mandatory"));
            };
            let clean: String = label
                .replace(' ', "_")
                .chars()
                .filter(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            name = format!("custom_{clean}");
        }
        name = name.to_lowercase();
        if RESTRICTED.contains(&name.as_str()) {
            name.push('1');
        }
        self.fieldname = Some(name.clone());
        Ok(name)
    }
}

impl Controller for CustomField {
    fn before_insert(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        self.set_fieldname().map(drop)
    }

    fn autoname(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        let fieldname = self.set_fieldname()?;
        self.base.name = format!("{}-{fieldname}", self.dt.as_deref().unwrap_or(""));
        Ok(())
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let dt = self.dt.clone().unwrap_or_default();
        let fieldname = self.fieldname.clone().unwrap_or_default();
        if fieldname.is_empty() {
            return Err(Error::validation("Fieldname not set for Custom Field"));
        }
        let previous = document::previous(ctx, &*self)?;
        let is_new = previous.is_none();
        let append = self.insert_after.as_deref() == Some("append");
        if is_new || append {
            let mut names: Vec<String> = ctx
                .doctype(&dt)?
                .fields
                .iter()
                .map(|f| f.fieldname.clone())
                .collect();
            for row in ctx
                .store
                .find(CustomField::DOCTYPE, &[("dt", Value::from(dt.as_str()))])?
            {
                names.push(text(&row, "fieldname").to_string());
            }
            if is_new && names.contains(&fieldname) {
                return Err(Error::validation(format!(
                    "A field with the name {fieldname} already exists in {dt}"
                )));
            }
            if append {
                self.insert_after = names.last().cloned();
            }
            let after = self.insert_after.as_deref().unwrap_or("");
            if let Some(i) = names.iter().position(|n| n == after) {
                self.base.idx = i64::try_from(i + 1).unwrap_or_default();
            }
        }
        if let Some(old) = previous {
            let (old, new) = (
                old.fieldtype.unwrap_or_default(),
                self.fieldtype.clone().unwrap_or_default(),
            );
            let allowed = ALLOWED_FIELDTYPE_CHANGE
                .iter()
                .any(|g| g.contains(&old.as_str()) && g.contains(&new.as_str()));
            if old != new && !allowed {
                return Err(Error::validation(format!(
                    "Fieldtype of {fieldname} in {dt} cannot be changed from {old} to {new}"
                )));
            }
        }
        Ok(())
    }

    fn on_update(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        update_db(ctx, &self.dt.clone().unwrap_or_default())
    }

    fn on_trash(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.base.owner.as_deref() == Some("Administrator") && ctx.user != "Administrator" {
            return Err(Error::validation(format!(
                "Custom Field {} is created by the Administrator and can only be deleted through the \
                 Administrator account.",
                self.label.as_deref().unwrap_or("")
            )));
        }
        let filters = [
            ("doc_type", Value::from(self.dt.clone().unwrap_or_default())),
            (
                "field_name",
                Value::from(self.fieldname.clone().unwrap_or_default()),
            ),
        ];
        ctx.store.delete(PropertySetter::DOCTYPE, &filters)?;
        bump();
        ctx.after_commit(bump);
        Ok(())
    }
}

impl Controller for PropertySetter {
    fn autoname(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        let field = [&self.field_name, &self.row_name]
            .into_iter()
            .find_map(|v| v.as_deref().filter(|s| !s.is_empty()))
            .unwrap_or("main");
        self.base.name = format!(
            "{}-{field}-{}",
            self.doc_type.as_deref().unwrap_or(""),
            self.property.as_deref().unwrap_or("")
        );
        Ok(())
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.property.as_deref() == Some("fieldtype")
            && self.field_name.as_deref() == Some("naming_series")
        {
            return Err(Error::validation(
                "Field type cannot be changed for naming_series",
            ));
        }
        // Dokumen baru menggantikan Property Setter lama untuk properti yang sama.
        if document::previous(ctx, &*self)?.is_none() {
            if let Some(row) = store::get(ctx.store, Self::DOCTYPE, &self.base.name)? {
                ctx.store
                    .delete(Self::DOCTYPE, &[("name", Value::from(text(&row, "name")))])?;
            }
        }
        Ok(())
    }

    fn on_update(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        update_db(ctx, &self.doc_type.clone().unwrap_or_default())
    }

    fn after_delete(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        update_db(ctx, &self.doc_type.clone().unwrap_or_default())
    }
}
