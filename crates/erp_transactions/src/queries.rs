//! Query pencarian Link `erpnext/controllers/queries.py` (TRX-09-005).
//!
//! Semua fungsi terdaftar dua kali dengan path Python [`PREFIX`]`<nama>`: sebagai query `search_link`/
//! `search_widget` ([`Registry::search_query`]) dan sebagai fungsi `/api/method`. Argumen sama dengan Python:
//! `doctype`, `txt`, `searchfield` (huruf, angka, `_`), `start`, `page_len`, `filters` (dict, list, atau teks
//! JSON). Balasannya list baris; kolom pertama nama dokumen (bentuk `as_list`).
//!
//! Permission sama dengan Python: query yang memakai `get_query`/`get_list` di Python memakai
//! [`frappe_core::query::get_list`] (izin DocType, User Permission, `if_owner`, share); cek `has_permission`
//! tambahan per dokumen ikut diport.
//!
//! Beda dengan Python:
//! - Baris yang cocok diambil semua lalu diurutkan (posisi `txt`, `idx`, nama) dan dipotong di memori, bukan di
//!   SQL; urutan teks mengikuti urutan byte, bukan collation database.
//! - `item_query` tidak memakai indeks pencarian item (`get_item_search_candidates`), sama dengan Python saat
//!   indeks tidak tersedia.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use frappe_core::meta::DocType;
use frappe_core::meta::serde::Deserialize;
use frappe_core::meta::serde_json::{self, Map, Value, json};
use frappe_core::method::Method;
use frappe_core::permissions::{self, Perm};
use frappe_core::query::{Filter, ListQuery, count, filters_from_json, get_all, get_list};
use frappe_core::search::SearchArgs;
use frappe_core::{Ctx, Error, Registry, Result, nestedset, num, store};

use crate::get_item_details::{get_applicable_item_taxes, get_latest_item_taxes};
use crate::value::{date, document, float, int, record, rows, set, setting_flag, text};

/// Awalan path Python fungsi di modul ini.
pub const PREFIX: &str = "erpnext.controllers.queries.";

/// `period_closing_doctypes` di `hooks.py`.
const PERIOD_CLOSING_DOCTYPES: [&str; 18] = [
    "Sales Invoice",
    "Purchase Invoice",
    "Journal Entry",
    "Bank Clearance",
    "Stock Entry",
    "Dunning",
    "Invoice Discounting",
    "Payment Entry",
    "Period Closing Voucher",
    "Process Deferred Accounting",
    "Asset",
    "Asset Capitalization",
    "Asset Repair",
    "Delivery Note",
    "Landed Cost Voucher",
    "Purchase Receipt",
    "Stock Reconciliation",
    "Subcontracting Receipt",
];

/// Argumen mentah query, dari `/api/method` atau `search_link`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
pub struct QueryArgs {
    /// DocType yang dicari.
    pub doctype: String,
    /// Teks ketikan pengguna.
    pub txt: String,
    /// Field pencarian; bawaan `name`.
    pub searchfield: Option<String>,
    /// Baris yang dilewati.
    pub start: Option<Value>,
    /// Jumlah baris (0 tanpa batas).
    pub page_len: Option<Value>,
    /// Filter tambahan.
    pub filters: Option<Value>,
}

impl From<&SearchArgs> for QueryArgs {
    fn from(args: &SearchArgs) -> Self {
        QueryArgs {
            doctype: args.doctype.clone(),
            txt: args.txt.clone(),
            searchfield: args.searchfield.clone(),
            start: args.start.clone(),
            page_len: args.page_length.clone().or_else(|| Some(Value::from(10))),
            filters: args.filters.clone(),
        }
    }
}

/// Argumen setelah `validate_and_sanitize_search_inputs`.
#[derive(Debug)]
struct Search {
    doctype: String,
    txt: String,
    searchfield: String,
    start: usize,
    page_len: usize,
    filters: Value,
}

impl Search {
    /// Filter pemanggil sebagai dict (kosong bila tidak ada).
    fn map(&self) -> Map<String, Value> {
        self.filters.as_object().cloned().unwrap_or_default()
    }

    /// `%txt%`.
    fn like(&self, field: &str) -> Filter {
        Filter::new(field, "like", format!("%{}%", self.txt))
    }

    /// `LIKE` untuk setiap field, tanpa duplikat.
    fn likes<'a>(&self, fields: impl IntoIterator<Item = &'a str>) -> Vec<Filter> {
        unique(fields).iter().map(|f| self.like(f)).collect()
    }

    fn page<T>(&self, rows: Vec<T>) -> Vec<T> {
        let limit = if self.page_len == 0 {
            usize::MAX
        } else {
            self.page_len
        };
        rows.into_iter().skip(self.start).take(limit).collect()
    }
}

type Rows = Vec<Vec<Value>>;
type Query = fn(&mut Ctx<'_>, &Search) -> Result<Rows>;

fn run(ctx: &mut Ctx<'_>, args: &QueryArgs, query: Query) -> Result<Rows> {
    let searchfield = args.searchfield.clone().filter(|f| !f.is_empty());
    if let Some(f) = &searchfield {
        if !f.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(Error::validation_kind(
                "DataError",
                format!("Invalid Search Field {f}"),
            ));
        }
    }
    // "DocType" sendiri bukan entri registry; hanya dipakai `get_doctypes_for_closing`
    if !args.doctype.is_empty() && args.doctype != "DocType" && !ctx.registry.has(&args.doctype) {
        return Ok(Vec::new());
    }
    let count = |v: &Option<Value>| {
        let n = v.as_ref().map_or(0, |v| num::cint(v, 0));
        usize::try_from(n).unwrap_or(0)
    };
    let filters = match &args.filters {
        Some(Value::String(s)) if s.trim().is_empty() => Value::Null,
        Some(Value::String(s)) => serde_json::from_str(s)?,
        Some(v) => v.clone(),
        None => Value::Null,
    };
    let search = Search {
        doctype: args.doctype.clone(),
        txt: args.txt.clone(),
        searchfield: searchfield.unwrap_or_else(|| "name".to_string()),
        start: count(&args.start),
        page_len: count(&args.page_len),
        filters,
    };
    query(ctx, &search)
}

fn unique<'a>(items: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for item in items {
        if !out.iter().any(|o| o == item) {
            out.push(item.to_string());
        }
    }
    out
}

/// `Meta.get_search_fields`: `search_fields` (bawaan `name`), selalu memuat `name`.
fn search_fields(meta: &DocType) -> Vec<String> {
    let mut fields: Vec<String> = meta
        .search_fields
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or("name")
        .split(',')
        .map(|f| f.trim().to_string())
        .collect();
    if !fields.iter().any(|f| f == "name") {
        fields.push("name".to_string());
    }
    fields
}

/// `get_fields`: `base` + field pencarian, dengan `title_field` di posisi kedua.
fn get_fields(ctx: &Ctx<'_>, doctype: &str, base: &[&str]) -> Result<Vec<String>> {
    let meta = ctx.doctype(doctype)?;
    let mut fields: Vec<String> = base.iter().map(|f| (*f).to_string()).collect();
    fields.extend(search_fields(meta));
    if let Some(title) = meta
        .title_field
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        if !fields.iter().any(|f| f == title) {
            fields.insert(1.min(fields.len()), title.to_string());
        }
    }
    Ok(unique(fields.iter().map(String::as_str)))
}

fn has_field(ctx: &Ctx<'_>, doctype: &str, field: &str) -> bool {
    ctx.doctype(doctype).is_ok_and(|m| m.field(field).is_some())
}

fn objects(rows: Vec<Map<String, Value>>) -> Vec<Value> {
    rows.into_iter().map(Value::Object).collect()
}

/// `frappe.get_list` dengan semua kolom.
fn listed(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    filters: Vec<Filter>,
    or_filters: Vec<Filter>,
    order_by: Option<&str>,
) -> Result<Vec<Value>> {
    let mut query = ListQuery::filtered(filters).fields(&["*"]);
    query.or_filters = or_filters;
    query.order_by = order_by.map(str::to_string);
    Ok(objects(get_list(ctx, doctype, &query)?))
}

/// `frappe.get_all`; DocType yang tidak terdaftar berarti tanpa baris.
fn all(ctx: &mut Ctx<'_>, doctype: &str, filters: Vec<Filter>) -> Result<Vec<Value>> {
    if !ctx.registry.has(doctype) {
        return Ok(Vec::new());
    }
    Ok(objects(get_all(
        ctx,
        doctype,
        &ListQuery::filtered(filters).fields(&["*"]),
    )?))
}

fn column(rows: &[Value], field: &str) -> BTreeSet<String> {
    rows.iter()
        .filter_map(|r| set(r, field))
        .map(str::to_string)
        .collect()
}

fn values(names: impl IntoIterator<Item = String>) -> Value {
    Value::Array(names.into_iter().map(Value::String).collect())
}

/// `name in (...)`; daftar kosong tidak mencocokkan apa pun.
fn name_in(field: &str, names: BTreeSet<String>) -> Filter {
    let list = if names.is_empty() {
        json!([""])
    } else {
        values(names)
    };
    Filter::new(field, "in", list)
}

fn project<S: AsRef<str>>(rows: &[Value], fields: &[S]) -> Rows {
    rows.iter()
        .map(|row| {
            fields
                .iter()
                .map(|f| row.get(f.as_ref()).cloned().unwrap_or(Value::Null))
                .collect()
        })
        .collect()
}

/// `CASE WHEN locate(lower(txt), lower(field)) > 0 THEN locate(...) ELSE 99999`.
fn locate(needle: &str, row: &Value, field: &str) -> usize {
    let Some(hay) = row.get(field).and_then(Value::as_str) else {
        return 99999;
    };
    let hay = hay.to_lowercase();
    hay.find(needle)
        .map_or(99999, |at| hay.get(..at).map_or(0, |p| p.chars().count()) + 1)
}

/// `ORDER BY locate(...), idx desc, tail...`.
fn rank(rows: &mut [Value], txt: &str, ranked: &[&str], tail: &[&str]) {
    let needle = txt.replace('%', "").to_lowercase();
    rows.sort_by_cached_key(|row| {
        let ranks: Vec<usize> = ranked.iter().map(|f| locate(&needle, row, f)).collect();
        let tail: Vec<String> = tail.iter().map(|f| text(row, f).to_string()).collect();
        (ranks, Reverse(int(row, "idx")), tail)
    });
}

fn client_filters(doctype: &str, filters: &Value) -> Result<Vec<Filter>> {
    filters_from_json(doctype, filters)
}

fn denied(message: impl Into<String>) -> Error {
    Error::PermissionDenied(message.into())
}

/// `has_permission(doctype, ptype, doc=name, throw=True)`.
fn check_doc(ctx: &mut Ctx<'_>, doctype: &str, ptype: Perm, name: &str) -> Result<()> {
    let row = store::get(ctx.store, doctype, name)?.ok_or_else(|| Error::not_found(doctype, name))?;
    permissions::check(ctx, doctype, ptype, Some(&row))
}

fn today(ctx: &Ctx<'_>) -> String {
    frappe_core::dates::iso(ctx.now().date())
}

fn employee_query(ctx: &mut Ctx<'_>, q: &Search) -> Result<Rows> {
    const DT: &str = "Employee";
    let fields = get_fields(ctx, DT, &["name", "employee_name"])?;
    let mut filters = client_filters(DT, &q.filters)?;
    filters.push(Filter::new("status", "in", json!(["Active", "Suspended"])));
    filters.push(Filter::new("docstatus", "<", 2));
    let search = q.likes(std::iter::once(q.searchfield.as_str()).chain(fields.iter().map(String::as_str)));
    let mut found = listed(ctx, DT, filters, search, None)?;
    rank(
        &mut found,
        &q.txt,
        &["name", "employee_name"],
        &["name", "employee_name"],
    );
    Ok(project(&q.page(found), &fields))
}

fn lead_query(ctx: &mut Ctx<'_>, q: &Search) -> Result<Rows> {
    const DT: &str = "Lead";
    let fields = get_fields(ctx, DT, &["name", "lead_name", "company_name"])?;
    let mut filters = client_filters(DT, &q.filters)?;
    filters.push(Filter::new("docstatus", "<", 2));
    filters.push(Filter::new("status", "!=", "Converted"));
    let searchable = search_fields(ctx.doctype(DT)?);
    let search = q.likes(
        [q.searchfield.as_str(), "lead_name", "company_name"]
            .into_iter()
            .chain(searchable.iter().map(String::as_str)),
    );
    let mut found = listed(ctx, DT, filters, search, None)?;
    rank(
        &mut found,
        &q.txt,
        &["name", "lead_name", "company_name"],
        &["name", "lead_name"],
    );
    Ok(project(&q.page(found), &fields))
}

fn tax_account_query(ctx: &mut Ctx<'_>, q: &Search) -> Result<Rows> {
    const DT: &str = "Account";
    let map = q.map();
    let company = map.get("company").and_then(Value::as_str).unwrap_or_default();
    let currency = record(ctx, "Company", company)?
        .map(|c| text(&c, "default_currency").to_string())
        .unwrap_or_default();
    let base = vec![
        Filter::new("docstatus", "!=", 2),
        Filter::eq("is_group", 0),
        Filter::eq("company", company),
        Filter::eq(
            "disabled",
            map.get("disabled").cloned().unwrap_or_else(|| json!(0)),
        ),
        q.like(&q.searchfield),
    ];
    let accounts = |ctx: &mut Ctx<'_>, filters: Vec<Filter>| -> Result<Vec<Value>> {
        let mut found = listed(ctx, DT, filters, Vec::new(), None)?;
        found.retain(|a| set(a, "account_currency").is_none_or(|c| c == currency));
        rank(&mut found, "", &[], &["name"]);
        Ok(q.page(found))
    };
    let mut typed = base.clone();
    let kinds = map.get("account_type").cloned().unwrap_or(Value::Null);
    typed.push(Filter::new("account_type", "in", kinds));
    let mut found = accounts(ctx, typed)?;
    if found.is_empty() {
        found = accounts(ctx, base)?;
    }
    Ok(project(&found, &["name", "parent_account"]))
}

/// `get_restriction_criterion`: tanpa pembatasan company, atau company diizinkan.
fn restriction(ctx: &mut Ctx<'_>, doctype: &str, company: &str) -> Result<BTreeSet<String>> {
    let allowed = all(
        ctx,
        "Company Restriction",
        vec![
            Filter::eq("parenttype", doctype),
            Filter::eq("parentfield", "allowed_companies"),
            Filter::eq("company", company),
        ],
    )?;
    Ok(column(&allowed, "parent"))
}

fn unrestricted(row: &Value, allowed: &BTreeSet<String>) -> bool {
    int(row, "restrict_to_companies") == 0 || allowed.contains(text(row, "name"))
}

fn party_query(ctx: &mut Ctx<'_>, q: &Search) -> Result<Rows> {
    let name_field = match q.doctype.as_str() {
        "Customer" => "customer_name",
        "Supplier" => "supplier_name",
        other => return Err(Error::validation(format!("Invalid party type: {other}"))),
    };
    let mut map = match &q.filters {
        Value::Null => Map::new(),
        Value::Object(map) => map.clone(),
        _ => return Err(Error::validation("Party query filters must be a dictionary")),
    };
    let company = map
        .remove("company")
        .and_then(|c| c.as_str().map(str::to_string))
        .filter(|c| !c.is_empty());
    let fields = get_fields(ctx, &q.doctype, &["name", name_field])?;
    let mut filters = client_filters(&q.doctype, &Value::Object(map))?;
    filters.push(Filter::new("docstatus", "<", 2));
    let search = q.likes(std::iter::once(q.searchfield.as_str()).chain(fields.iter().map(String::as_str)));
    let mut found = listed(ctx, &q.doctype, filters, search, None)?;
    if let Some(company) = company {
        let allowed = restriction(ctx, &q.doctype, &company)?;
        found.retain(|r| unrestricted(r, &allowed));
    }
    rank(&mut found, &q.txt, &["name", name_field], &["name", name_field]);
    Ok(project(&q.page(found), &fields))
}

/// Aturan `Party Specific Item` pihak, per `restrict_based_on` (`get_party_rules`).
fn party_item_rules(
    ctx: &mut Ctx<'_>,
    party_type: &str,
    party: &str,
) -> Result<BTreeMap<String, BTreeSet<String>>> {
    let group_type = format!("{party_type} Group");
    let group_field = group_type.to_lowercase().replace(' ', "_");
    let group = record(ctx, party_type, party)?
        .map(|p| text(&p, &group_field).to_string())
        .unwrap_or_default();
    let mut groups = BTreeSet::new();
    if !group.is_empty() && ctx.registry.has(&group_type) {
        groups.extend(nestedset::ancestors_of(ctx, &group_type, &group)?);
        groups.insert(group);
    }
    let rules = all(
        ctx,
        "Party Specific Item",
        vec![Filter::new("party_type", "in", json!([party_type, group_type]))],
    )?;
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for rule in rules {
        let applies = if text(&rule, "party_type") == party_type {
            text(&rule, "party") == party
        } else {
            groups.contains(text(&rule, "party"))
        };
        if applies {
            out.entry(text(&rule, "restrict_based_on").to_string())
                .or_default()
                .insert(text(&rule, "based_on_value").to_string());
        }
    }
    Ok(out)
}

/// `item_query`; `templates` diisi hanya untuk item subkontrak (template yang punya BOM bawaan).
fn items(
    ctx: &mut Ctx<'_>,
    q: &Search,
    filters: &Value,
    templates: Option<&BTreeSet<String>>,
) -> Result<Rows> {
    const DT: &str = "Item";
    let mut filters = filters.clone();
    let mut company = None;
    let mut rules = BTreeMap::new();
    if let Some(map) = filters.as_object_mut() {
        company = map
            .remove("company")
            .and_then(|c| c.as_str().map(str::to_string))
            .filter(|c| !c.is_empty());
        let party = ["customer", "supplier"].into_iter().find_map(|key| {
            let name = map.get(key).and_then(Value::as_str).filter(|p| !p.is_empty())?;
            Some((key, name.to_string()))
        });
        match party {
            Some((key, party)) => {
                map.remove(key);
                let party_type = if key == "customer" { "Customer" } else { "Supplier" };
                rules = party_item_rules(ctx, party_type, &party)?;
            }
            None => {
                map.remove("customer");
                map.remove("supplier");
            }
        }
    }
    let mut base = client_filters(DT, &filters)?;
    base.push(Filter::new("docstatus", "<", 2));
    base.push(Filter::eq("disabled", 0));
    base.push(Filter::eq("has_variants", 0));

    let meta = ctx.doctype(DT)?;
    let searchable = search_fields(meta);
    let candidates = unique(searchable.iter().map(String::as_str).chain([
        q.searchfield.as_str(),
        "item_code",
        "item_group",
        "item_name",
    ]));
    let mut fields: Vec<&str> = candidates
        .iter()
        .map(String::as_str)
        .filter(|f| *f == "name" || meta.field(f).is_some())
        .collect();
    if !fields.contains(&"description") && count(ctx, DT, &[])? < 50_000 {
        fields.push("description");
    }
    let mut search = q.likes(fields);
    let barcodes = all(ctx, "Item Barcode", vec![q.like("barcode")])?;
    let parents = column(&barcodes, "parent");
    if !parents.is_empty() {
        search.push(name_in("name", parents));
    }

    let mut found = listed(ctx, DT, base, search, None)?;
    let now = ctx.now().date();
    found.retain(|r| date(r, "end_of_life").is_none_or(|d| d > now));
    if let Some(company) = company {
        let allowed = restriction(ctx, DT, &company)?;
        found.retain(|r| unrestricted(r, &allowed));
    }
    if ["Item", "Item Group", "Brand"]
        .iter()
        .any(|k| rules.contains_key(*k))
    {
        let empty = BTreeSet::new();
        let names = rules.get("Item").unwrap_or(&empty);
        let brands = rules.get("Brand").unwrap_or(&empty);
        let mut groups = BTreeSet::new();
        for group in rules.get("Item Group").unwrap_or(&empty) {
            groups.extend(nestedset::descendants_of(ctx, "Item Group", group)?);
            groups.insert(group.clone());
        }
        found.retain(|r| {
            names.contains(text(r, "name"))
                || names.contains(text(r, "variant_of"))
                || groups.contains(text(r, "item_group"))
                || brands.contains(text(r, "brand"))
        });
    }
    if let Some(templates) = templates {
        found.retain(|r| set(r, "default_bom").is_some() || templates.contains(text(r, "variant_of")));
    }
    rank(&mut found, &q.txt, &["name", "item_name"], &["name", "item_name"]);

    let mut select = vec!["name".to_string()];
    select.extend(
        searchable
            .iter()
            .filter(|f| *f != "name" && *f != "description")
            .cloned(),
    );
    let mut found = q.page(found);
    if searchable.iter().any(|f| f == "description") {
        select.push("description".to_string());
        for row in &mut found {
            let long = text(row, "description").len() > 40;
            if long {
                let short: String = text(row, "description").chars().take(40).collect();
                if let Some(map) = row.as_object_mut() {
                    map.insert("description".into(), Value::from(format!("{short}...")));
                }
            }
        }
    }
    Ok(project(&found, &select))
}

fn item_query(ctx: &mut Ctx<'_>, q: &Search) -> Result<Rows> {
    items(ctx, q, &q.filters, None)
}

fn subcontracted_item_query(ctx: &mut Ctx<'_>, q: &Search) -> Result<Rows> {
    let templates = all(ctx, "Item", vec![Filter::new("default_bom", "is", "set")])?;
    let filters = json!({"is_stock_item": 1, "is_sub_contracted_item": 1});
    items(ctx, q, &filters, Some(&column(&templates, "name")))
}

fn bom(ctx: &mut Ctx<'_>, q: &Search) -> Result<Rows> {
    const DT: &str = "BOM";
    let fields = get_fields(ctx, DT, &["name", "item"])?;
    let mut filters = client_filters(DT, &q.filters)?;
    filters.push(Filter::eq("docstatus", 1));
    filters.push(Filter::eq("is_active", 1));
    filters.push(q.like(&q.searchfield));
    let mut found = listed(ctx, DT, filters, Vec::new(), None)?;
    rank(&mut found, &q.txt, &["name"], &["name"]);
    let limit = if q.page_len == 0 { 20 } else { q.page_len };
    let found: Vec<Value> = found.into_iter().skip(q.start).take(limit).collect();
    Ok(project(&found, &fields))
}

fn get_project_name(ctx: &mut Ctx<'_>, q: &Search) -> Result<Rows> {
    const DT: &str = "Project";
    let map = q.map();
    let mut filters = vec![Filter::new(
        "status",
        "not in",
        json!(["Completed", "Cancelled", "On hold"]),
    )];
    if let Some(customer) = map
        .get("customer")
        .and_then(Value::as_str)
        .filter(|c| !c.is_empty())
    {
        filters.push(Filter::new("customer", "in", json!([customer, ""])));
    }
    if let Some(company) = map
        .get("company")
        .and_then(Value::as_str)
        .filter(|c| !c.is_empty())
    {
        filters.push(Filter::eq("company", company));
    }
    let meta = ctx.doctype(DT)?;
    let searchable: Vec<String> = search_fields(meta)
        .into_iter()
        .filter(|f| f != "customer" && f != "status")
        .filter(|f| meta.field(f).is_none_or(|df| df.permlevel == 0))
        .collect();
    let fields = get_fields(ctx, DT, &["name", "project_name"])?;
    let found = if q.txt.is_empty() {
        let mut found = listed(ctx, DT, filters, Vec::new(), None)?;
        rank(&mut found, "", &[], &["name"]);
        found
    } else {
        let search = searchable.iter().map(|f| q.like(f)).collect();
        let mut found = listed(ctx, DT, filters, search, None)?;
        let needle = q.txt.to_lowercase();
        found.sort_by_cached_key(|r| {
            (
                locate(&needle, r, "project_name"),
                Reverse(int(r, "idx")),
                text(r, "name").to_string(),
            )
        });
        found
    };
    Ok(project(&q.page(found), &fields))
}

fn get_delivery_notes_to_be_billed(ctx: &mut Ctx<'_>, q: &Search) -> Result<Rows> {
    const DT: &str = "Delivery Note";
    let fields = get_fields(ctx, DT, &["name", "customer", "posting_date"])?;
    let original = all(
        ctx,
        DT,
        vec![
            Filter::eq("docstatus", 1),
            Filter::eq("is_return", 0),
            Filter::new("per_billed", ">", 0),
        ],
    )?;
    let original = column(&original, "name");
    let mut filters = client_filters(DT, &q.filters)?;
    filters.push(Filter::eq("docstatus", 1));
    filters.push(Filter::new(
        "status",
        "not in",
        json!(["Stopped", "Closed", "Return Issued"]),
    ));
    filters.push(q.like(&q.searchfield));
    filters.push(Filter::new("per_billed", "<", 100));
    let order = format!("{} asc", q.searchfield);
    let mut found = listed(ctx, DT, filters, Vec::new(), Some(&order))?;
    found.retain(|r| {
        int(r, "is_return") == 0
            || float(r, "grand_total") == 0.0
            || original.contains(text(r, "return_against"))
    });
    Ok(project(&q.page(found), &fields))
}

/// `get_allowed_on_purchase_receipt`: nilai User Permission yang berlaku untuk Purchase Receipt.
fn allowed_on_receipt(ctx: &mut Ctx<'_>, link_doctype: &str) -> Result<BTreeSet<String>> {
    let rules = permissions::user_permissions(ctx)?;
    Ok(rules
        .get(link_doctype)
        .into_iter()
        .flatten()
        .filter(|p| p.applicable_for.is_empty() || p.applicable_for == "Purchase Receipt")
        .map(|p| p.doc.clone())
        .collect())
}

fn get_delivery_notes_to_be_received(ctx: &mut Ctx<'_>, q: &Search) -> Result<Rows> {
    const DT: &str = "Delivery Note";
    let map = q.map();
    let value = |key: &str| map.get(key).and_then(Value::as_str).filter(|v| !v.is_empty());
    let Some(receiving) = value("represents_company").or_else(|| value("company")) else {
        return Ok(Vec::new());
    };
    permissions::check(ctx, "Purchase Receipt", Perm::Create, None)?;
    let companies = allowed_on_receipt(ctx, "Company")?;
    if !companies.is_empty() && !companies.contains(receiving) {
        return Err(denied(format!(
            "You are not permitted to receive into Company <strong>{receiving}</strong>"
        )));
    }
    let fields = get_fields(ctx, DT, &["name", "customer", "posting_date", "company"])?;
    let warehouses = allowed_on_receipt(ctx, "Warehouse")?;

    let packed = all(ctx, "Packed Item", vec![Filter::eq("parenttype", DT)])?;
    let bundles = column(&packed, "parent_detail_docname");
    let lines = all(ctx, "Delivery Note Item", Vec::new())?;
    let pending_lines: Vec<&Value> = lines
        .iter()
        .filter(|l| {
            let factor = float(l, "conversion_factor");
            let returned = float(l, "returned_qty") / if factor == 0.0 { 1.0 } else { factor };
            int(l, "docstatus") == 1
                && int(l, "closed") == 0
                && float(l, "qty") > float(l, "received_qty") + returned
                && !bundles.contains(text(l, "name"))
        })
        .collect();
    let by_name: BTreeMap<&str, &Value> = lines.iter().map(|l| (text(l, "name"), l)).collect();
    let pending_packed: Vec<&Value> = packed
        .iter()
        .filter(|p| {
            let Some(bundle) = by_name.get(text(p, "parent_detail_docname")) else {
                return false;
            };
            let qty = Some(float(bundle, "stock_qty"))
                .filter(|q| *q != 0.0)
                .unwrap_or_else(|| float(bundle, "qty"));
            int(p, "docstatus") == 1
                && int(bundle, "closed") == 0
                && qty != 0.0
                && float(p, "qty") * (1.0 - float(bundle, "returned_qty") / qty) > float(p, "received_qty")
        })
        .collect();
    let pending = pending_lines.iter().chain(&pending_packed);
    let mut open: BTreeSet<String> = pending.clone().map(|r| text(r, "parent").to_string()).collect();
    if !warehouses.is_empty() {
        for row in pending {
            if set(row, "target_warehouse").is_some_and(|w| !warehouses.contains(w)) {
                open.remove(text(row, "parent"));
            }
        }
    }

    let mut filters = vec![
        Filter::eq("docstatus", 1),
        Filter::eq("is_return", 0),
        Filter::eq("is_internal_customer", 1),
        Filter::eq("represents_company", receiving),
        Filter::new("status", "not in", json!(["Closed", "Stopped"])),
        q.like(&q.searchfield),
        name_in("name", open),
    ];
    if let Some(name) = value("delivery_note") {
        filters.push(Filter::eq("name", name));
    }
    if let Some(supplier) = value("supplier") {
        let company = record(ctx, "Supplier", supplier)?
            .map(|s| text(&s, "represents_company").to_string())
            .unwrap_or_default();
        filters.push(Filter::eq("company", company));
    }
    let suppliers = allowed_on_receipt(ctx, "Supplier")?;
    if !suppliers.is_empty() {
        let senders = all(
            ctx,
            "Supplier",
            vec![
                name_in("name", suppliers),
                Filter::eq("is_internal_supplier", 1),
                Filter::eq("disabled", 0),
            ],
        )?;
        filters.push(name_in("company", column(&senders, "represents_company")));
    }
    let order = format!("{} asc", q.searchfield);
    let mut query = ListQuery::filtered(filters).fields(&["*"]);
    query.order_by = Some(order);
    let found = objects(get_all(ctx, DT, &query)?);
    Ok(project(&q.page(found), &fields))
}

/// Saldo batch dari satu sumber: `(batch, gudang) -> qty` untuk ledger yang lolos filter.
fn batch_balances(ctx: &mut Ctx<'_>, q: &Search, bundled: bool) -> Result<Vec<(String, f64)>> {
    let map = q.map();
    let value = |key: &str| map.get(key).and_then(Value::as_str).filter(|v| !v.is_empty());
    let flag = |key: &str| {
        map.get(key)
            .is_some_and(|v| num::cint(v, 0) != 0 || v == &json!(true))
    };
    let mut filters = vec![
        Filter::eq("is_cancelled", 0),
        Filter::eq("item_code", value("item_code").unwrap_or_default()),
    ];
    if let Some(warehouse) = value("warehouse") {
        filters.push(Filter::eq("warehouse", warehouse));
    }
    if let (false, Some(day), Some(time)) = (flag("is_inward"), value("posting_date"), value("posting_time"))
    {
        filters.push(Filter::new("posting_datetime", "<=", format!("{day} {time}")));
    }
    let ledger = all(ctx, "Stock Ledger Entry", filters)?;
    let mut sums: BTreeMap<(String, String), f64> = BTreeMap::new();
    for entry in &ledger {
        if !bundled {
            if let Some(batch) = set(entry, "batch_no") {
                *sums
                    .entry((batch.to_string(), text(entry, "warehouse").to_string()))
                    .or_default() += float(entry, "actual_qty");
            }
            continue;
        }
        let Some(bundle) = set(entry, "serial_and_batch_bundle") else {
            continue;
        };
        for line in all(ctx, "Serial and Batch Entry", vec![Filter::eq("parent", bundle)])? {
            if let Some(batch) = set(&line, "batch_no") {
                *sums
                    .entry((batch.to_string(), text(&line, "warehouse").to_string()))
                    .or_default() += float(&line, "qty");
            }
        }
    }
    Ok(sums
        .into_iter()
        .filter(|(_, qty)| *qty != 0.0)
        .map(|((batch, _), qty)| (batch, qty))
        .collect())
}

fn dated(prefix: &str, row: &Value, field: &str) -> Value {
    set(row, field).map_or(Value::Null, |d| Value::from(format!("{prefix}-{d}")))
}

fn get_batch_no(ctx: &mut Ctx<'_>, q: &Search) -> Result<Rows> {
    const DT: &str = "Batch";
    const PAGE: usize = 300;
    permissions::check(ctx, DT, Perm::Select, None)?;
    let map = q.map();
    let value = |key: &str| map.get(key).and_then(Value::as_str).filter(|v| !v.is_empty());
    let flag = |key: &str| {
        map.get(key)
            .is_some_and(|v| num::cint(v, 0) != 0 || v == &json!(true))
    };
    let item = value("item_code").unwrap_or_default().to_string();
    let extra: Vec<String> = search_fields(ctx.doctype(DT)?)
        .into_iter()
        .filter(|f| f != "name" && f != "batch_id")
        .collect();
    let matching = if q.txt.is_empty() {
        Vec::new()
    } else {
        let fields = ["batch_id", "name"]
            .into_iter()
            .chain(extra.iter().map(String::as_str));
        let mut query = ListQuery::default().fields(&["name"]);
        query.or_filters = q.likes(fields);
        objects(get_all(ctx, DT, &query)?)
    };
    let matching = column(&matching, "name");
    let expiry = value("posting_date").map_or_else(|| today(ctx), str::to_string);

    // [batch_no, qty, MFG-, EXP-, field pencarian...]; qty dijumlahkan per batch
    let mut order: Vec<String> = Vec::new();
    let mut batches: BTreeMap<String, (f64, Vec<Value>)> = BTreeMap::new();
    for bundled in [false, true] {
        let mut found = Vec::new();
        for (name, qty) in batch_balances(ctx, q, bundled)? {
            let Some(batch) = record(ctx, DT, &name)? else {
                continue;
            };
            let expired = set(&batch, "expiry_date").is_some_and(|d| d < expiry.as_str());
            if int(&batch, "disabled") != 0
                || (!flag("include_expired_batches") && expired)
                || (!q.txt.is_empty() && !matching.contains(&name))
            {
                continue;
            }
            let mut rest = vec![
                dated("MFG", &batch, "manufacturing_date"),
                dated("EXP", &batch, "expiry_date"),
            ];
            rest.extend(extra.iter().map(|f| batch.get(f).cloned().unwrap_or(Value::Null)));
            found.push((text(&batch, "batch_id").to_string(), name, qty, rest));
        }
        // urut batch_id lalu gudang (urutan gudang dipertahankan sort stabil)
        found.sort_by(|a, b| a.0.cmp(&b.0));
        for (_, name, qty, rest) in found.into_iter().skip(q.start).take(PAGE) {
            batches
                .entry(name.clone())
                .and_modify(|(sum, _)| *sum += qty)
                .or_insert_with(|| {
                    order.push(name);
                    (qty, rest)
                });
        }
    }
    let mut out: Vec<(String, Vec<Value>)> = order
        .into_iter()
        .filter_map(|name| {
            let (qty, rest) = batches.remove(&name)?;
            if qty <= 0.0 {
                return None;
            }
            let mut row = vec![json!(qty)];
            row.extend(rest);
            Some((name, row))
        })
        .collect();
    if flag("is_inward") {
        let used: BTreeSet<String> = out.iter().map(|(name, _)| name.clone()).collect();
        let mut filters = vec![Filter::eq("item", item.as_str()), Filter::eq("disabled", 0)];
        if !used.is_empty() {
            filters.push(Filter::new("name", "not in", values(used)));
        }
        let mut query = ListQuery::filtered(filters).fields(&["name", "batch_qty"]);
        query.order_by = Some("creation desc".to_string());
        query.limit_start = q.start;
        query.limit = Some(PAGE);
        if !q.txt.is_empty() {
            query.or_filters = vec![q.like("batch_id"), q.like("name")];
        }
        for row in objects(get_all(ctx, DT, &query)?) {
            let qty = row.get("batch_qty").cloned().unwrap_or(Value::Null);
            out.push((text(&row, "name").to_string(), vec![qty]));
        }
    }
    if out.is_empty() {
        return Ok(Vec::new());
    }
    let names = out.iter().map(|(name, _)| name.clone()).collect();
    let visible = listed(
        ctx,
        DT,
        vec![name_in("name", names), Filter::eq("item", item.as_str())],
        Vec::new(),
        None,
    )?;
    let numbers: BTreeMap<&str, Value> = visible
        .iter()
        .map(|b| (text(b, "name"), b.get("batch_id").cloned().unwrap_or(Value::Null)))
        .collect();
    Ok(out
        .into_iter()
        .filter_map(|(name, rest)| {
            let number = numbers.get(name.as_str())?.clone();
            let mut row = vec![Value::from(name), number];
            row.extend(rest);
            Some(row)
        })
        .collect())
}

fn get_account_list(ctx: &mut Ctx<'_>, q: &Search) -> Result<Rows> {
    const DT: &str = "Account";
    let mut filters = client_filters(DT, &q.filters)?;
    if !filters.iter().any(|f| f.field == "is_group") {
        filters.push(Filter::eq("is_group", 0));
    }
    if !q.txt.is_empty() {
        filters.push(q.like(&q.searchfield));
    }
    let found = listed(ctx, DT, filters, Vec::new(), None)?;
    Ok(project(&q.page(found), &["name", "parent_account"]))
}

fn get_blanket_orders(ctx: &mut Ctx<'_>, q: &Search) -> Result<Rows> {
    const DT: &str = "Blanket Order";
    let map = q.map();
    let value = |key: &str| map.get(key).and_then(Value::as_str).filter(|v| !v.is_empty());
    let mut party = value("party").map(str::to_string);
    if let Some(quotation_to) = value("quotation_to") {
        let field = match quotation_to {
            "Lead" => Some("lead_name"),
            "Prospect" => Some("prospect_name"),
            "CRM Deal" => Some("crm_deal"),
            _ => None,
        };
        party = match (party, field) {
            (party, _) if quotation_to == "Customer" => party,
            (Some(party), Some(field)) if has_field(ctx, "Customer", field) => {
                let found = all(ctx, "Customer", vec![Filter::eq(field, party)])?;
                found.first().map(|c| text(c, "name").to_string())
            }
            _ => None,
        };
    }
    let kind = map.get("blanket_order_type").cloned().unwrap_or(Value::Null);
    let selling = kind.as_str() == Some("Selling");
    let lines = all(
        ctx,
        "Blanket Order Item",
        vec![
            Filter::eq("item_code", map.get("item").cloned().unwrap_or(Value::Null)),
            Filter::eq("parenttype", DT),
            Filter::eq("closed", 0),
        ],
    )?;
    let mut filters = vec![
        Filter::eq("docstatus", 1),
        Filter::new("status", "!=", "Closed"),
        Filter::new("name", "like", format!("%{}%", q.txt)),
        Filter::eq("blanket_order_type", kind),
        Filter::eq(
            if selling { "customer" } else { "supplier" },
            party.map_or(Value::Null, Value::from),
        ),
        Filter::eq("company", map.get("company").cloned().unwrap_or(Value::Null)),
        name_in("name", column(&lines, "parent")),
    ];
    if let Some(currency) = value("currency") {
        filters.push(Filter::eq("currency", currency));
    }
    if let Some(day) = value("transaction_date") {
        filters.push(Filter::new("to_date", ">=", day));
    }
    let found = listed(ctx, DT, filters, Vec::new(), None)?;
    Ok(project(
        &q.page(found),
        &["name", "blanket_order_type", "to_date"],
    ))
}

/// Akun P&L atau bertipe salah satu `types`, bukan grup dan aktif.
fn ledger_accounts(ctx: &mut Ctx<'_>, q: &Search, types: &[&str]) -> Result<Vec<Value>> {
    let mut filters = vec![Filter::eq("is_group", 0), Filter::eq("disabled", 0)];
    if !q.txt.is_empty() {
        filters.push(q.like("name"));
    }
    if let Some(company) = q.map().get("company").and_then(Value::as_str) {
        if !company.is_empty() {
            filters.push(Filter::eq("company", company));
        }
    }
    let mut found = listed(ctx, "Account", filters, Vec::new(), None)?;
    found.retain(|a| text(a, "report_type") == "Profit and Loss" || types.contains(&text(a, "account_type")));
    Ok(found)
}

fn get_income_account(ctx: &mut Ctx<'_>, q: &Search) -> Result<Rows> {
    let mut found = ledger_accounts(ctx, q, &["Income Account", "Temporary"])?;
    rank(&mut found, "", &[], &["name"]);
    Ok(project(&found, &["name"]))
}

fn get_expense_account(ctx: &mut Ctx<'_>, q: &Search) -> Result<Rows> {
    let types = [
        "Expense Account",
        "Fixed Asset",
        "Temporary",
        "Asset Received But Not Billed",
        "Capital Work in Progress",
    ];
    Ok(project(&ledger_accounts(ctx, q, &types)?, &["name"]))
}

/// `get_dimension_filter_map()[(dimension, account)]`: `(Allow?, nilai)`.
fn dimension_filter(
    ctx: &mut Ctx<'_>,
    dimension: &str,
    account: &str,
) -> Result<Option<(bool, BTreeSet<String>)>> {
    let mut out: Option<(bool, BTreeSet<String>)> = None;
    let filters = all(
        ctx,
        "Accounting Dimension Filter",
        vec![Filter::eq("disabled", 0), Filter::eq("fieldname", dimension)],
    )?;
    for filter in filters {
        let name = text(&filter, "name");
        let doctype = text(&filter, "accounting_dimension");
        let dimensions = all(
            ctx,
            "Accounting Dimension",
            vec![Filter::eq("document_type", doctype)],
        )?;
        if !dimensions.is_empty() && dimensions.iter().all(|d| int(d, "disabled") != 0) {
            continue;
        }
        let Some(full) = document(ctx, "Accounting Dimension Filter", name)? else {
            continue;
        };
        if !rows(&full, "accounts")
            .iter()
            .any(|a| text(a, "applicable_on_account") == account)
        {
            continue;
        }
        let entry =
            out.get_or_insert_with(|| (text(&filter, "allow_or_restrict") == "Allow", BTreeSet::new()));
        entry
            .1
            .extend(column(rows(&full, "dimensions"), "dimension_value"));
    }
    Ok(out)
}

fn get_filtered_dimensions(ctx: &mut Ctx<'_>, q: &Search) -> Result<Rows> {
    let map = q.map();
    let value = |key: &str| map.get(key).and_then(Value::as_str).unwrap_or_default();
    let allowed = dimension_filter(ctx, value("dimension"), value("account"))?;
    let meta = ctx.doctype(&q.doctype)?;
    let mut filters = Vec::new();
    if meta.is_tree && meta.field("is_group").is_some() {
        filters.push(Filter::eq("is_group", 0));
    }
    if meta.field("disabled").is_some() {
        filters.push(Filter::new("disabled", "!=", 1));
    }
    if meta.field("company").is_some() {
        filters.push(Filter::eq(
            "company",
            map.get("company").cloned().unwrap_or(Value::Null),
        ));
    }
    let searchable = search_fields(meta);
    let search = searchable
        .iter()
        .filter(|f| {
            meta.field(f)
                .is_none_or(|df| df.fieldtype != frappe_core::meta::FieldType::Check)
        })
        .map(|f| q.like(f))
        .collect();
    let fields = unique(std::iter::once("name").chain(searchable.iter().map(String::as_str)));
    if let Some((allow, names)) = allowed {
        let op = if allow { "in" } else { "not in" };
        filters.push(Filter::new("name", op, values(names)));
    }
    let found = listed(ctx, &q.doctype, filters, search, Some("name asc"))?;
    Ok(project(&q.page(found), &fields))
}

fn warehouse_query(ctx: &mut Ctx<'_>, q: &Search) -> Result<Rows> {
    const DT: &str = "Warehouse";
    let conditions = |doctype: &str| -> Vec<Filter> {
        q.filters
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| match row.as_array().map(Vec::as_slice) {
                Some(
                    [
                        Value::String(dt),
                        Value::String(field),
                        Value::String(op),
                        value,
                        ..,
                    ],
                ) if dt == doctype => Some(Filter::new(field.as_str(), op.as_str(), value.clone())),
                _ => None,
            })
            .collect()
    };
    let meta = ctx.doctype(DT)?;
    let titled = meta
        .extra
        .get("show_title_field_in_link")
        .is_some_and(|v| num::cint(v, 0) != 0);
    let title = meta.title_field.as_deref().filter(|t| titled && !t.is_empty());
    let shown = title.unwrap_or("name").to_string();
    let searchfield = title.unwrap_or(&q.searchfield).to_string();

    let mut filters = vec![q.like(&searchfield)];
    filters.extend(conditions(DT));
    let found = listed(ctx, DT, filters, Vec::new(), None)?;
    let with_stock = ctx.registry.has("Bin") && permissions::has_permission(ctx, "Bin", Perm::Read, None)?;
    let bins = if with_stock {
        all(ctx, "Bin", conditions("Bin"))?
    } else {
        Vec::new()
    };
    let mut out: Vec<(f64, String, Vec<Value>)> = Vec::new();
    for warehouse in &found {
        let label = warehouse.get(&shown).cloned().unwrap_or(Value::Null);
        let key = text(warehouse, &shown).to_string();
        if !with_stock {
            out.push((0.0, key, vec![label]));
            continue;
        }
        let stock: Vec<Option<f64>> = bins
            .iter()
            .filter(|b| text(b, "warehouse") == text(warehouse, "name"))
            .map(|b| Some(float(b, "actual_qty")))
            .collect();
        for qty in if stock.is_empty() { vec![None] } else { stock } {
            let note = qty.map_or_else(|| "0".to_string(), |q| format!("{q:.2}"));
            let row = vec![label.clone(), Value::from(format!("Actual Qty : {note}"))];
            out.push((qty.unwrap_or(0.0), key.clone(), row));
        }
    }
    out.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    Ok(q.page(out.into_iter().map(|(_, _, row)| row).collect()))
}

fn get_batch_numbers(ctx: &mut Ctx<'_>, q: &Search) -> Result<Rows> {
    const DT: &str = "Batch";
    let mut filters = vec![Filter::eq("disabled", 0)];
    if let Some(item) = q.map().get("item").and_then(Value::as_str) {
        if !item.is_empty() {
            filters.push(Filter::eq("item", item));
        }
    }
    let search = vec![q.like("batch_id"), q.like("name")];
    let mut found = listed(ctx, DT, filters, search, None)?;
    let now = ctx.now().date();
    found.retain(|b| date(b, "expiry_date").is_none_or(|d| d >= now));
    found.sort_by_cached_key(|b| (text(b, "batch_id").to_string(), text(b, "name").to_string()));
    Ok(project(&q.page(found), &["name", "batch_id", "item"]))
}

fn item_manufacturer_query(ctx: &mut Ctx<'_>, q: &Search) -> Result<Rows> {
    let map = q.map();
    let Some(item) = map
        .get("item_code")
        .and_then(Value::as_str)
        .filter(|i| !i.is_empty())
    else {
        return Ok(Vec::new());
    };
    check_doc(ctx, "Item", Perm::Read, item)?;
    let filters = vec![q.like("manufacturer"), Filter::eq("item_code", item)];
    let found = all(ctx, "Item Manufacturer", filters)?;
    Ok(project(&q.page(found), &["manufacturer", "manufacturer_part_no"]))
}

/// Dokumen submit yang namanya cocok, bisa dibatasi pada yang memuat `item_code`.
fn submitted_with_item(ctx: &mut Ctx<'_>, q: &Search, doctype: &str) -> Result<Rows> {
    let mut filters = vec![
        Filter::eq("docstatus", 1),
        Filter::new("name", "like", format!("%{}%", q.txt)),
    ];
    if let Some(item) = q.map().get("item_code").and_then(Value::as_str) {
        if !item.is_empty() {
            let lines = all(
                ctx,
                &format!("{doctype} Item"),
                vec![Filter::eq("item_code", item), Filter::eq("parenttype", doctype)],
            )?;
            filters.push(name_in("name", column(&lines, "parent")));
        }
    }
    let found = listed(ctx, doctype, filters, Vec::new(), Some("name asc"))?;
    Ok(project(&q.page(found), &["name"]))
}

fn get_purchase_receipts(ctx: &mut Ctx<'_>, q: &Search) -> Result<Rows> {
    submitted_with_item(ctx, q, "Purchase Receipt")
}

fn get_purchase_invoices(ctx: &mut Ctx<'_>, q: &Search) -> Result<Rows> {
    submitted_with_item(ctx, q, "Purchase Invoice")
}

fn get_doctypes_for_closing(_ctx: &mut Ctx<'_>, q: &Search) -> Result<Rows> {
    let txt = q.txt.to_lowercase();
    Ok(PERIOD_CLOSING_DOCTYPES
        .iter()
        .filter(|d| d.to_lowercase().contains(&txt))
        .map(|d| vec![Value::from(*d)])
        .collect())
}

fn get_tax_template(ctx: &mut Ctx<'_>, q: &Search) -> Result<Rows> {
    const DT: &str = "Item Tax Template";
    let map = q.map();
    let group_value = map.get("item_group").unwrap_or(&Value::Null);
    let (Some(item_code), true) = (
        map.get("item_code").and_then(Value::as_str),
        group_value.is_string() || group_value.is_null(),
    ) else {
        return Err(denied("Invalid Item Code or Item Group"));
    };
    check_doc(ctx, "Item", Perm::Read, item_code)?;
    let item = document(ctx, "Item", item_code)?.ok_or_else(|| Error::not_found("Item", item_code))?;
    let company = map.get("company").cloned().unwrap_or(Value::Null);
    let mut taxes = rows(&item, "taxes").to_vec();
    let mut group = group_value.as_str().unwrap_or_default().to_string();
    // batas kedalaman: pohon grup yang rusak (siklus) tidak boleh membuat loop tanpa akhir
    for _ in 0..64 {
        let Some(doc) = document(ctx, "Item Group", &group)? else {
            break;
        };
        taxes.extend_from_slice(rows(&doc, "taxes"));
        group = text(&doc, "parent_item_group").to_string();
    }
    if taxes.is_empty() {
        let mut search = Vec::new();
        if !q.txt.is_empty() {
            let meta = ctx.doctype(DT)?;
            let mut fields = vec!["name".to_string()];
            fields.extend(meta.title_field.clone().filter(|t| !t.is_empty()));
            if meta.search_fields.as_deref().is_some_and(|s| !s.is_empty()) {
                fields.extend(search_fields(meta));
            }
            search = fields.iter().map(|f| q.like(f.trim())).collect();
        }
        let filters = vec![Filter::eq("disabled", 0), Filter::eq("company", company)];
        return Ok(project(&listed(ctx, DT, filters, search, None)?, &["name"]));
    }
    let valid_from = match map.get("valid_from") {
        Some(Value::Array(list)) => list.get(1).cloned(),
        other => other.cloned(),
    };
    let args = json!({
        "item_code": item_code,
        "posting_date": valid_from,
        "tax_category": map.get("tax_category"),
        "company": company,
        "base_net_rate": map.get("base_net_rate"),
    });
    let applicable = get_latest_item_taxes(&get_applicable_item_taxes(ctx, &args, &taxes)?);
    let txt = q.txt.to_lowercase();
    let templates: BTreeSet<String> = applicable
        .iter()
        .filter(|t| text(t, "tax_category") == text(&args, "tax_category"))
        .map(|t| text(t, "item_tax_template").to_string())
        .filter(|t| t.to_lowercase().contains(&txt))
        .collect();
    if templates.is_empty() {
        return Ok(Vec::new());
    }
    let found = listed(ctx, DT, vec![name_in("name", templates)], Vec::new(), None)?;
    Ok(project(&found, &["name"]))
}

fn get_payment_terms_for_references(ctx: &mut Ctx<'_>, q: &Search) -> Result<Rows> {
    const DT: &str = "Payment Schedule";
    let map = q.map();
    let reference = match map.get("reference") {
        Some(Value::String(s)) if !s.is_empty() => s.clone(),
        None | Some(Value::Null | Value::String(_)) => return Ok(Vec::new()),
        Some(_) => return Err(denied("Invalid reference")),
    };
    let mut parenttype = map
        .get("reference_doctype")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if parenttype.is_empty() {
        let found = all(ctx, DT, vec![Filter::eq("parent", reference.as_str())])?;
        parenttype = found
            .first()
            .map(|r| text(r, "parenttype").to_string())
            .unwrap_or_default();
    }
    if parenttype.is_empty() {
        return Ok(Vec::new());
    }
    check_doc(ctx, &parenttype, Perm::Read, &reference)?;
    let mut terms = all(
        ctx,
        DT,
        vec![
            Filter::eq("parent", reference.as_str()),
            Filter::eq("parenttype", parenttype.as_str()),
        ],
    )?;
    if q.page_len > 0 {
        terms.truncate(q.page_len);
    }
    Ok(project(&terms, &["payment_term"]))
}

fn get_filtered_child_rows(ctx: &mut Ctx<'_>, q: &Search) -> Result<Rows> {
    let map = q.map();
    let Some(parent) = map
        .get("parent")
        .and_then(Value::as_str)
        .filter(|p| !p.is_empty())
    else {
        return Err(denied("Parent document is required to search child rows"));
    };
    if !ctx.doctype(&q.doctype)?.istable {
        return Err(denied(format!("{} is not a child table", q.doctype)));
    }
    let children = all(ctx, &q.doctype, vec![Filter::eq("parent", parent)])?;
    let parenttype = children
        .first()
        .map(|r| text(r, "parenttype").to_string())
        .unwrap_or_default();
    if parenttype.is_empty() || record(ctx, &parenttype, parent)?.is_none() {
        return Ok(Vec::new());
    }
    check_doc(ctx, &parenttype, Perm::Read, parent)?;
    let mut filters = client_filters(&q.doctype, &q.filters)?;
    filters.push(Filter::eq("parenttype", parenttype.as_str()));
    let mut found = all(ctx, &q.doctype, filters)?;
    if !q.txt.is_empty() {
        let txt = q.txt.to_lowercase();
        let number = txt.replace('#', "");
        found.retain(|r| {
            int(r, "idx").to_string().starts_with(&number)
                || text(r, "item_code").to_lowercase().starts_with(&txt)
                || text(r, "name").to_lowercase().starts_with(&txt)
        });
    }
    found.sort_by_key(|r| int(r, "idx"));
    Ok(q.page(found)
        .iter()
        .map(|r| {
            let label = format!("#{}, {}", int(r, "idx"), text(r, "item_code"));
            vec![Value::from(label)]
        })
        .collect())
}

/// `get_allowed_uoms` satu item: UOM stok, konversi template ber-UOM stok sama, lalu milik item.
fn allowed_uoms(ctx: &mut Ctx<'_>, item: &Value) -> Result<Vec<(String, f64)>> {
    const DT: &str = "UOM Conversion Detail";
    let stock_uom = text(item, "stock_uom").to_string();
    let mut conversions = Vec::new();
    let template = text(item, "variant_of").to_string();
    let template_uom = record(ctx, "Item", &template)?.map(|t| text(&t, "stock_uom").to_string());
    let mut parents = Vec::new();
    if template_uom.as_deref() == Some(stock_uom.as_str()) {
        parents.push(template);
    }
    parents.push(text(item, "name").to_string());
    for parent in parents {
        let filters = vec![
            Filter::eq("parent", parent.as_str()),
            Filter::eq("parenttype", "Item"),
        ];
        let mut found = all(ctx, DT, filters)?;
        found.sort_by_key(|r| int(r, "idx"));
        conversions.extend(found);
    }
    let mut out = vec![(stock_uom, 1.0)];
    for row in conversions {
        let factor = float(&row, "conversion_factor");
        if factor > 0.0 {
            let uom = text(&row, "uom");
            match out.iter_mut().find(|(u, _)| u == uom) {
                Some(entry) => entry.1 = factor,
                None => out.push((uom.to_string(), factor)),
            }
        }
    }
    Ok(out)
}

fn get_item_uom_query(ctx: &mut Ctx<'_>, q: &Search) -> Result<Rows> {
    if setting_flag(
        ctx,
        "Stock Settings",
        "allow_uom_with_conversion_rate_defined_in_item",
    )? {
        let map = q.map();
        let Some(code) = map
            .get("item_code")
            .and_then(Value::as_str)
            .filter(|c| !c.is_empty())
        else {
            return Ok(Vec::new());
        };
        let found = listed(ctx, "Item", vec![Filter::eq("name", code)], Vec::new(), None)?;
        let Some(item) = found.first() else {
            return Ok(Vec::new());
        };
        let txt = q.txt.to_lowercase();
        return Ok(allowed_uoms(ctx, item)?
            .into_iter()
            .filter(|(uom, _)| uom.to_lowercase().contains(&txt))
            .skip(q.start)
            .take(q.page_len)
            .map(|(uom, factor)| vec![Value::from(uom), json!(factor)])
            .collect());
    }
    let filters = vec![q.like("name"), Filter::eq("enabled", 1)];
    let found = listed(ctx, "UOM", filters, Vec::new(), None)?;
    Ok(project(&q.page(found), &["name"]))
}

fn get_warehouse_address(ctx: &mut Ctx<'_>, q: &Search) -> Result<Rows> {
    let map = q.map();
    let Some(warehouse) = map
        .get("warehouse")
        .and_then(Value::as_str)
        .filter(|w| !w.is_empty())
    else {
        return Ok(Vec::new());
    };
    check_doc(ctx, "Warehouse", Perm::Read, warehouse)?;
    let links = all(
        ctx,
        "Dynamic Link",
        vec![
            Filter::eq("parenttype", q.doctype.as_str()),
            Filter::eq("link_doctype", "Warehouse"),
            Filter::eq("link_name", warehouse),
        ],
    )?;
    let filters = vec![
        name_in("name", column(&links, "parent")),
        Filter::eq("disabled", 0),
        q.like("name"),
    ];
    let found = all(ctx, &q.doctype, filters)?;
    Ok(project(&q.page(found), &["name"]))
}

fn get_party_advance_accounts(ctx: &mut Ctx<'_>, q: &Search) -> Result<Rows> {
    const DT: &str = "Account";
    let map = q.map();
    let value = |key: &str| map.get(key).and_then(Value::as_str).filter(|v| !v.is_empty());
    let (account_type, root_type) = match value("party_type") {
        Some("Customer") => ("Receivable", "Liability"),
        Some("Supplier") => ("Payable", "Asset"),
        _ => return Err(Error::validation("Party Type must be Customer or Supplier")),
    };
    let company = value("company").unwrap_or_default();
    let mut currencies: BTreeSet<String> = value("party_currency").map(str::to_string).into_iter().collect();
    currencies.extend(
        record(ctx, "Company", company)?.and_then(|c| set(&c, "default_currency").map(str::to_string)),
    );
    if let Some(account) = value("account") {
        let currency = record(ctx, DT, account)?.map(|a| text(&a, "account_currency").to_string());
        currencies.retain(|c| Some(c) == currency.as_ref());
    }
    if currencies.is_empty() {
        return Ok(Vec::new());
    }
    let filters = vec![
        Filter::eq("company", company),
        Filter::eq("account_type", account_type),
        Filter::eq("root_type", root_type),
        Filter::eq("is_group", 0),
        Filter::eq("disabled", 0),
        Filter::new("account_currency", "in", values(currencies)),
        Filter::new("name", "like", format!("%{}%", q.txt)),
    ];
    let found = listed(ctx, DT, filters, Vec::new(), Some("name asc"))?;
    Ok(project(&q.page(found), &["name"]))
}

/// Mendaftarkan query. Setiap query hanya didaftarkan bila DocType yang dicarinya dilayani Rust.
pub fn register(reg: &mut Registry) -> &mut Registry {
    macro_rules! queries {
        ($($name:ident: $($doctype:literal),*;)*) => {$(
            if [$($doctype),*].iter().all(|d| reg.has(d)) {
                let path = format!("{PREFIX}{}", stringify!($name));
                reg.search_query(&path, |ctx, args| run(ctx, &QueryArgs::from(args), $name));
                reg.whitelist(
                    &path,
                    Method::new(|ctx: &mut Ctx<'_>, args: QueryArgs| run(ctx, &args, $name)),
                );
            }
        )*};
    }
    queries! {
        employee_query: "Employee";
        lead_query: "Lead";
        tax_account_query: "Account", "Company";
        party_query: "Customer", "Supplier";
        item_query: "Item";
        subcontracted_item_query: "Item";
        bom: "BOM";
        get_project_name: "Project";
        get_delivery_notes_to_be_billed: "Delivery Note";
        get_delivery_notes_to_be_received: "Delivery Note", "Delivery Note Item", "Purchase Receipt";
        get_batch_no: "Batch", "Stock Ledger Entry";
        get_account_list: "Account";
        get_blanket_orders: "Blanket Order", "Blanket Order Item";
        get_income_account: "Account";
        get_filtered_dimensions: "Accounting Dimension Filter";
        get_expense_account: "Account";
        warehouse_query: "Warehouse";
        get_batch_numbers: "Batch";
        item_manufacturer_query: "Item", "Item Manufacturer";
        get_purchase_receipts: "Purchase Receipt";
        get_purchase_invoices: "Purchase Invoice";
        get_doctypes_for_closing: "Sales Invoice", "Purchase Invoice";
        get_tax_template: "Item", "Item Tax Template";
        get_payment_terms_for_references: "Payment Schedule";
        get_filtered_child_rows: "Sales Invoice", "Purchase Invoice";
        get_item_uom_query: "UOM", "Stock Settings";
        get_warehouse_address: "Warehouse", "Dynamic Link";
        get_party_advance_accounts: "Account", "Company";
    }
    reg
}
