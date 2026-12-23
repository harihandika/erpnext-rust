//! Master Batch (STK-02-001) dan Serial No (STK-02-017). Port `stock/doctype/batch/batch.py`,
//! `stock/doctype/serial_no/serial_no.py`, dan bagian `stock/serial_batch_identity.py` (nomor fisik unik per Item,
//! tanpa membedakan huruf besar/kecil).
//!
//! Nama dokumen Batch dan Serial No berupa hash; nomor fisiknya di `batch_id` / `serial_no`. Indeks unik
//! `lower(nomor), item` dibuat `bench migrate` di database bersama; di sini dicek di `validate`.
//!
//! Belum: `split_batch`, `get_batch_qty` per bundle, pengembalian nomor seri saat Batch dihapus
//! (`revert_series_if_last`), dan pemilihan nomor seri otomatis untuk transaksi keluar.

use std::cell::Cell;

use frappe_core::document::{self, Controller};
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::chrono::{Days, NaiveDate};
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::naming::{self, hash_name};
use frappe_core::num::cint;
use frappe_core::scheduler::Frequency;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Registry, Result, defaults, single};

use crate::balance::ValuationMethod;
use crate::ledger::valuation_method;
use crate::{Batch, Item, SerialNo, StockLedgerEntry, StockSettings};

fn s(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("")
}

fn set(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|v| !v.is_empty())
}

fn throw<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::validation(message))
}

fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

fn flag(row: &Row, key: &str) -> bool {
    row.get(key).is_some_and(|v| cint(v, 0) != 0)
}

fn bold(text: &str) -> String {
    format!("<strong>{text}</strong>")
}

fn item(ctx: &mut Ctx<'_>, item_code: &str) -> Result<Row> {
    Ok(store::get(ctx.store, Item::DOCTYPE, item_code)?.unwrap_or_default())
}

fn to_row<T: frappe_core::meta::serde::Serialize>(doc: &T) -> Result<Row> {
    match serde_json::to_value(doc)? {
        Value::Object(row) => Ok(row),
        _ => Ok(Row::new()),
    }
}

/// Nomor fisik Batch/Serial No (`SerialBatchIdentity`): kolom item dan kolom nomor.
#[derive(Debug, Clone, Copy)]
pub struct Identity {
    doctype: &'static str,
    item_field: &'static str,
    number_field: &'static str,
}

/// Batch: `item` + `batch_id`.
pub const BATCH: Identity = Identity {
    doctype: Batch::DOCTYPE,
    item_field: "item",
    number_field: "batch_id",
};

/// Serial No: `item_code` + `serial_no`.
pub const SERIAL_NO: Identity = Identity {
    doctype: SerialNo::DOCTYPE,
    item_field: "item_code",
    number_field: "serial_no",
};

impl Identity {
    /// Dokumen dengan nomor fisik `number` (huruf besar/kecil sama) untuk Item `item_code`.
    pub fn records(&self, ctx: &mut Ctx<'_>, item_code: &str, number: &str) -> Result<Vec<String>> {
        let lower = number.to_lowercase();
        let rows = ctx
            .store
            .find(self.doctype, &[(self.item_field, Value::from(item_code))])?;
        Ok(rows
            .iter()
            .filter(|r| text(r, self.number_field).to_lowercase() == lower)
            .map(|r| text(r, "name").to_string())
            .collect())
    }

    /// Nama dokumen untuk nomor fisik `number`; `SerialBatchNotFoundError` bila tidak ada.
    pub fn resolve(&self, ctx: &mut Ctx<'_>, item_code: &str, number: &str) -> Result<String> {
        let found = self.records(ctx, item_code, number.trim())?;
        match found.as_slice() {
            [one] => Ok(one.clone()),
            [] => Err(Error::validation_kind(
                "SerialBatchNotFoundError",
                format!(
                    "{} {} does not exist for Item {item_code}",
                    self.doctype,
                    number.trim()
                ),
            )),
            _ => throw(format!(
                "{} {} matches multiple records for Item {item_code}",
                self.doctype,
                number.trim()
            )),
        }
    }

    /// Indeks unik `unique_<item>_<nomor>`: tolak dokumen lain dengan nomor yang sama.
    fn check_unique(&self, ctx: &mut Ctx<'_>, name: &str, item_code: &str, number: &str) -> Result<()> {
        if self
            .records(ctx, item_code, number)?
            .iter()
            .any(|other| other != name)
        {
            return Err(Error::validation_kind(
                "UniqueValidationError",
                format!("{} {number} already exists for Item {item_code}", self.doctype),
            ));
        }
        Ok(())
    }
}

/// `_make_naming_series_key`.
fn naming_series_key(prefix: &str) -> String {
    if prefix.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = prefix
        .split('.')
        .map(|p| {
            if p.starts_with('{') {
                p.to_string()
            } else {
                p.to_uppercase()
            }
        })
        .collect();
    format!("{}.#####", parts.join("."))
}

/// `get_batch_naming_series`: seri Batch dari Stock Settings, kosong bila tidak memakai naming series.
pub fn batch_naming_series(ctx: &mut Ctx<'_>) -> Result<String> {
    if cint(
        &single::get_value(ctx, StockSettings::DOCTYPE, "use_naming_series")?,
        0,
    ) == 0
    {
        return Ok(String::new());
    }
    let prefix = single::get_value(ctx, StockSettings::DOCTYPE, "naming_series_prefix")?;
    let prefix = prefix.as_str().filter(|p| !p.is_empty()).unwrap_or("BATCH-");
    Ok(naming_series_key(prefix))
}

/// `get_name_from_hash`: 7 karakter hash huruf besar.
fn hash_batch_id(ctx: &mut Ctx<'_>) -> String {
    hash_name(ctx.now())
        .chars()
        .take(7)
        .collect::<String>()
        .to_uppercase()
}

impl Batch {
    /// `get_company`.
    fn company(&self, ctx: &mut Ctx<'_>) -> Result<String> {
        if let (Some(doctype), Some(name)) = (set(&self.reference_doctype), set(&self.reference_name)) {
            let has_company = ctx
                .registry
                .get(doctype)
                .is_ok_and(|m| m.field("company").is_some());
            if has_company {
                let row = store::get(ctx.store, doctype, name)?.unwrap_or_default();
                if !text(&row, "company").is_empty() {
                    return Ok(text(&row, "company").to_string());
                }
            }
        }
        Ok(defaults::get_default(ctx, "company", "__default")?.unwrap_or_default())
    }
}

impl Controller for Batch {
    fn before_naming(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let batch_id = s(&self.batch_id).trim().to_string();
        self.batch_id = Some(batch_id.clone());
        if !batch_id.is_empty() {
            return Ok(());
        }
        let item_code = s(&self.item).to_string();
        let row = item(ctx, &item_code)?;
        if !flag(&row, "create_new_batch") {
            return Err(Error::validation_kind("MandatoryError", "Batch ID is mandatory"));
        }
        let own_series = text(&row, "batch_number_series").to_string();
        loop {
            let doc = to_row(&*self)?;
            let candidate = if !own_series.is_empty() {
                naming::make_autoname(ctx, &own_series, &doc)?
            } else {
                let series = batch_naming_series(ctx)?;
                if series.is_empty() {
                    hash_batch_id(ctx)
                } else {
                    naming::make_autoname(ctx, &series, &doc)?
                }
            };
            // nomor yang sudah dibuat manual dilewati
            if BATCH.records(ctx, &item_code, &candidate)?.is_empty() {
                self.batch_id = Some(candidate);
                return Ok(());
            }
        }
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let item_code = s(&self.item).to_string();
        // item_has_batch_enabled
        let row = item(ctx, &item_code)?;
        if row.get("has_batch_no").is_some_and(|v| cint(v, 1) == 0) {
            return throw("The selected item cannot have Batch");
        }
        BATCH.check_unique(ctx, &self.base.name, &item_code, s(&self.batch_id))?;
        // set_batchwise_valuation
        if document::previous(ctx, &*self)?.is_none() {
            let company = self.company(ctx)?;
            let moving_average =
                valuation_method(ctx, &item_code, &company)? == ValuationMethod::MovingAverage;
            let skip = cint(
                &single::get_value(ctx, StockSettings::DOCTYPE, "do_not_use_batchwise_valuation")?,
                0,
            ) != 0;
            self.use_batchwise_valuation = !(moving_average && skip);
        }
        if let (Some(from), Some(to)) = (self.manufacturing_date, self.expiry_date) {
            if to < from {
                return Err(Error::validation_kind(
                    "InvalidDates",
                    format!(
                        "{} must be after {}",
                        bold("Expiry Date"),
                        bold("Manufacturing Date")
                    ),
                ));
            }
        }
        Ok(())
    }

    fn before_save(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        // set_manufacturing_date
        if self.manufacturing_date.is_none() {
            if let (Some(doctype), Some(name)) = (set(&self.reference_doctype), set(&self.reference_name)) {
                let has_date = ctx
                    .registry
                    .get(doctype)
                    .is_ok_and(|m| m.field("posting_date").is_some());
                if has_date {
                    let row = store::get(ctx.store, doctype, name)?.unwrap_or_default();
                    self.manufacturing_date =
                        NaiveDate::parse_from_str(text(&row, "posting_date"), "%Y-%m-%d").ok();
                }
            }
            self.manufacturing_date = self.manufacturing_date.or_else(|| Some(ctx.now().date()));
        }
        // set_expiry_date
        let row = item(ctx, s(&self.item))?;
        let has_expiry = flag(&row, "has_expiry_date");
        let shelf_life = row.get("shelf_life_in_days").map_or(0, |v| cint(v, 0));
        if self.expiry_date.is_none() && has_expiry && shelf_life != 0 {
            self.expiry_date = self.manufacturing_date.and_then(|d| {
                if shelf_life > 0 {
                    d.checked_add_days(Days::new(shelf_life.unsigned_abs()))
                } else {
                    d.checked_sub_days(Days::new(shelf_life.unsigned_abs()))
                }
            });
        }
        if has_expiry && self.expiry_date.is_none() {
            return throw(format!(
                "Please set {} for Batched Item {}, which is used to set {} on Submit.",
                bold("Shelf Life in Days"),
                s(&self.item),
                bold("Batch Expiry Date")
            ));
        }
        Ok(())
    }
}

/// Kolom yang hanya boleh diubah transaksi stok (`STOCK_MANAGED_FIELDS`).
const STOCK_MANAGED_FIELDS: &[(&str, &str)] = &[
    ("item_code", "Item Code"),
    ("warehouse", "Warehouse"),
    ("batch_no", "Batch No"),
    ("status", "Status"),
    ("company", "Company"),
    ("customer", "Customer"),
    ("purchase_rate", "Incoming Rate"),
];

thread_local! {
    static VIA_STOCK_LEDGER: Cell<bool> = const { Cell::new(false) };
}

/// Menjalankan `f` sebagai posting stok (`serial_no.via_stock_ledger = True`): gudang dan kolom stok boleh diisi.
pub fn via_stock_ledger<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    let before = VIA_STOCK_LEDGER.with(|v| v.replace(true));
    let out = f();
    VIA_STOCK_LEDGER.with(|v| v.set(before));
    out
}

fn is_via_stock_ledger() -> bool {
    VIA_STOCK_LEDGER.with(Cell::get)
}

/// `get_maintenance_status`.
pub fn maintenance_status(
    warranty: Option<NaiveDate>,
    amc: Option<NaiveDate>,
    today: NaiveDate,
) -> Option<&'static str> {
    let mut status = None;
    if warranty.is_some_and(|d| d < today) {
        status = Some("Out of Warranty");
    }
    if amc.is_some_and(|d| d < today) {
        status = Some("Out of AMC");
    }
    if amc.is_some_and(|d| d >= today) {
        status = Some("Under AMC");
    }
    if warranty.is_some_and(|d| d >= today) {
        status = Some("Under Warranty");
    }
    status
}

/// `get_serial_nos`: daftar nomor dari teks dipisah baris atau koma.
pub fn serial_nos(text: &str) -> Vec<String> {
    text.trim()
        .replace(',', "\n")
        .split('\n')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

impl Controller for SerialNo {
    fn before_naming(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        self.serial_no = Some(s(&self.serial_no).trim().to_string());
        Ok(())
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let previous = document::previous(ctx, &*self)?;
        let via_ledger = is_via_stock_ledger();
        if previous.is_none() && set(&self.warehouse).is_some() && !via_ledger {
            return Err(Error::validation_kind(
                "SerialNoCannotCreateDirectError",
                "New Serial No cannot have Warehouse. Warehouse must be set by Stock Entry or Purchase Receipt",
            ));
        }
        SERIAL_NO.check_unique(ctx, &self.base.name, s(&self.item_code), s(&self.serial_no))?;
        let today = ctx.now().date();
        self.maintenance_status =
            maintenance_status(self.warranty_expiry_date, self.amc_expiry_date, today).map(str::to_string);
        if let Some(previous) = previous.filter(|_| !via_ledger) {
            // dibandingkan lewat struct agar angka dari PostgreSQL (teks desimal) tidak dianggap berubah
            let (before, now) = (serde_json::to_value(&previous)?, serde_json::to_value(&*self)?);
            for (field, label) in STOCK_MANAGED_FIELDS {
                if before.get(field) != now.get(field) {
                    let label = ctx
                        .registry
                        .get(SerialNo::DOCTYPE)?
                        .field(field)
                        .and_then(|f| f.label.clone())
                        .unwrap_or_else(|| label.to_string());
                    return Err(Error::validation_kind(
                        "SerialNoCannotCannotChangeError",
                        format!("{label} cannot be changed for Serial No."),
                    ));
                }
            }
        }
        Ok(())
    }

    fn on_trash(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let filters = [
            ("item_code", Value::from(s(&self.item_code))),
            ("is_cancelled", Value::from(0)),
        ];
        let name = self.base.name.to_uppercase();
        for entry in ctx.store.find(StockLedgerEntry::DOCTYPE, &filters)? {
            if serial_nos(text(&entry, "serial_no"))
                .iter()
                .any(|n| n.to_uppercase() == name)
            {
                return throw(format!(
                    "Cannot delete Serial No {}, as it is used in stock transactions",
                    s(&self.serial_no)
                ));
            }
        }
        Ok(())
    }
}

/// Method Python yang digantikan [`update_maintenance_status`].
pub const MAINTENANCE_STATUS_JOB: &str =
    "erpnext.stock.doctype.serial_no.serial_no.update_maintenance_status";

/// Job harian: perbarui `maintenance_status` Serial No yang garansi/AMC-nya sudah lewat.
pub fn update_maintenance_status(ctx: &mut Ctx<'_>) -> Result<()> {
    let today = ctx.now().date();
    let date = |row: &Row, key: &str| NaiveDate::parse_from_str(text(row, key), "%Y-%m-%d").ok();
    for row in ctx.store.find(SerialNo::DOCTYPE, &[])? {
        if matches!(text(&row, "maintenance_status"), "Out of Warranty" | "Out of AMC") {
            continue;
        }
        let (warranty, amc) = (date(&row, "warranty_expiry_date"), date(&row, "amc_expiry_date"));
        if !(warranty.is_some_and(|d| d < today) || amc.is_some_and(|d| d < today)) {
            continue;
        }
        let status = maintenance_status(warranty, amc, today);
        store::set_value(
            ctx.store,
            SerialNo::DOCTYPE,
            text(&row, "name"),
            &[("maintenance_status", status.map_or(Value::Null, Value::from))],
        )?;
    }
    Ok(())
}

/// Mendaftarkan job harian Serial No.
pub fn register_jobs(reg: &mut Registry) -> &mut Registry {
    reg.scheduler_event(
        Frequency::DailyMaintenance,
        MAINTENANCE_STATUS_JOB,
        update_maintenance_status,
    )
}
