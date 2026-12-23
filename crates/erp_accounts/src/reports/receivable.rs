//! Accounts Receivable dan Accounts Payable. Port inti `accounts/report/accounts_receivable/accounts_receivable.py`
//! (`ReceivablePayableReport`) dari Payment Ledger Entry: saldo per voucher (invoiced, paid, credit note,
//! outstanding), retur dilipat ke faktur asalnya, umur piutang per rentang, dan detail faktur/pihak.
//!
//! Termasuk `based_on_payment_terms`, `group_by_party`, future payments, filter penjualan (sales person,
//! sales partner, customer/supplier group, territory, payment terms template), delivery notes, dan sales person.
//!
//! Belum: Employee Advance/Payroll, revaluasi kurs (`err_journals`), nilai filter "(Not Set)", pembatasan User
//! Permission, dan chart. Filter yang belum didukung ditolak "not supported yet".

use std::collections::{BTreeSet, HashMap, HashSet};

use frappe_core::float::rounded;
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::Value;
use frappe_core::report::{Column, ReportResult};
use frappe_core::store::Row;
use frappe_core::{Ctx, Result};

use super::{company_currency, date, get, list, num, number, on, throw, with_children};

/// Laporan Accounts Receivable.
pub fn accounts_receivable(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    run(ctx, filters, "Receivable")
}

/// Laporan Accounts Payable.
pub fn accounts_payable(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    run(ctx, filters, "Payable")
}

/// Satu baris saldo voucher (`build_voucher_dict`).
#[derive(Debug, Clone, Default)]
struct Balance {
    voucher_type: String,
    voucher_no: String,
    party: String,
    party_type: String,
    account: String,
    posting_date: Option<NaiveDate>,
    account_currency: String,
    cost_center: String,
    project: String,
    remarks: String,
    invoiced: f64,
    paid: f64,
    credit_note: f64,
    invoiced_ac: f64,
    paid_ac: f64,
    credit_note_ac: f64,
    outstanding: f64,
    outstanding_ac: f64,
    invoice_grand_total: f64,
    /// Terisi hanya pada baris per termin.
    due_date: Option<NaiveDate>,
    payment_term: String,
}

/// Pembayaran sesudah tanggal laporan terhadap satu faktur.
#[derive(Debug, Clone)]
struct Future {
    amount: f64,
    base_amount: f64,
    label: String,
}

/// (faktur, pihak) -> pembayaran mendatang.
type Futures = HashMap<(String, String), Vec<Future>>;

/// Rentang umur dari teks filter `range` (`"30, 60, 90, 120"`).
pub(crate) fn ranges(filters: &Row) -> Vec<String> {
    let text = match get(filters, "range") {
        "" => "30, 60, 90, 120",
        t => t,
    };
    text.split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
        .map(str::to_string)
        .collect()
}

/// Judul kolom umur (`setup_ageing_columns`): `<0`, `0-30`, ..., `121-Above`; indeksnya nomor `range`.
pub(crate) fn ageing_labels(ranges: &[String]) -> Vec<String> {
    let mut labels = vec!["<0".to_string()];
    let mut previous = 0i64;
    for current in ranges.iter().map(String::as_str).chain(["Above"]) {
        labels.push(format!("{previous}-{current}"));
        if let Ok(value) = current.parse::<i64>() {
            previous = value + 1;
        }
    }
    labels
}

/// Nilai umur per rentang (`set_ageing` dan `get_ageing_data`).
pub fn ageing(
    outstanding: f64,
    entry_date: Option<NaiveDate>,
    age_as_on: NaiveDate,
    ranges: &[String],
) -> (i64, Vec<f64>, f64) {
    // indeks 0 = "<0", 1..=len+1 = rentang
    let mut buckets = vec![0.0; ranges.len() + 2];
    let Some(entry) = entry_date else {
        return (0, buckets, 0.0);
    };
    let age = (age_as_on - entry).num_days();
    let index = ranges
        .iter()
        .position(|days| age <= days.parse::<i64>().unwrap_or(0))
        .unwrap_or(ranges.len());
    buckets[index + 1] = outstanding;
    if entry > age_as_on {
        let mut buckets = vec![0.0; ranges.len() + 2];
        buckets[0] = outstanding;
        return (age, buckets, 0.0);
    }
    let total_due = buckets[1..].iter().sum();
    (age, buckets, total_due)
}

fn unsupported(filters: &Row) -> Result<()> {
    for key in ["handle_employee_advances", "for_revaluation_journals"] {
        if on(filters, key) {
            return throw(format!("Filter {key} is not supported yet"));
        }
    }
    Ok(())
}

/// Nilai filter beserta turunannya di pohon `doctype` (kosong = tanpa filter).
fn tree_filter(ctx: &mut Ctx<'_>, filters: &Row, key: &str, doctype: &str) -> Result<HashSet<String>> {
    let names = list(filters, key);
    if names.is_empty() || !ctx.registry.has(doctype) {
        return Ok(names.into_iter().collect());
    }
    Ok(with_children(ctx, doctype, &names)?.into_iter().collect())
}

/// `get_sales_invoices_or_customers_based_on_sales_person`: (customer, sales invoice) milik sales person.
fn sales_person_records(
    ctx: &mut Ctx<'_>,
    filters: &Row,
) -> Result<Option<(HashSet<String>, HashSet<String>)>> {
    let persons = tree_filter(ctx, filters, "sales_person", "Sales Person")?;
    if persons.is_empty() {
        return Ok(None);
    }
    let mut customers = HashSet::new();
    let mut invoices = HashSet::new();
    if ctx.registry.has("Sales Team") {
        for r in ctx.store.find("Sales Team", &[])? {
            if !persons.contains(get(&r, "sales_person")) {
                continue;
            }
            match get(&r, "parenttype") {
                "Customer" => customers.insert(get(&r, "parent").to_string()),
                "Sales Invoice" => invoices.insert(get(&r, "parent").to_string()),
                _ => false,
            };
        }
    }
    Ok(Some((customers, invoices)))
}

/// Filter grup, territory, dan payment terms template atas pihak atau voucher lawan.
struct PartyFilter {
    /// Pihak yang lolos grup dan territory (`None` = semua).
    parties: Option<HashSet<String>>,
    /// (pihak, faktur) yang lolos payment terms template (`None` = semua).
    templates: Option<(HashSet<String>, HashSet<String>)>,
}

impl PartyFilter {
    fn of(ctx: &mut Ctx<'_>, filters: &Row, account_type: &str) -> Result<PartyFilter> {
        let receivable = account_type == "Receivable";
        let (party_doctype, group_key, group_doctype, invoice_doctype) = if receivable {
            ("Customer", "customer_group", "Customer Group", "Sales Invoice")
        } else {
            ("Supplier", "supplier_group", "Supplier Group", "Purchase Invoice")
        };
        let groups = tree_filter(ctx, filters, group_key, group_doctype)?;
        let territories = if receivable {
            tree_filter(ctx, filters, "territory", "Territory")?
        } else {
            HashSet::new()
        };
        let templates: HashSet<String> = list(filters, "payment_terms_template").into_iter().collect();
        if groups.is_empty() && territories.is_empty() && templates.is_empty() {
            return Ok(PartyFilter {
                parties: None,
                templates: None,
            });
        }
        let rows = if ctx.registry.has(party_doctype) {
            ctx.store.find(party_doctype, &[])?
        } else {
            Vec::new()
        };
        let parties = (!groups.is_empty() || !territories.is_empty()).then(|| {
            rows.iter()
                .filter(|r| {
                    (groups.is_empty() || groups.contains(get(r, group_key)))
                        && (territories.is_empty() || territories.contains(get(r, "territory")))
                })
                .map(|r| get(r, "name").to_string())
                .collect()
        });
        let templates = if templates.is_empty() {
            None
        } else {
            let by_party = rows
                .iter()
                .filter(|r| templates.contains(get(r, "payment_terms")))
                .map(|r| get(r, "name").to_string())
                .collect();
            let by_invoice = if ctx.registry.has(invoice_doctype) {
                ctx.store
                    .find(
                        invoice_doctype,
                        &[("company", Value::from(get(filters, "company")))],
                    )?
                    .iter()
                    .filter(|r| templates.contains(get(r, "payment_terms_template")))
                    .map(|r| get(r, "name").to_string())
                    .collect()
            } else {
                HashSet::new()
            };
            Some((by_party, by_invoice))
        };
        Ok(PartyFilter { parties, templates })
    }

    fn accepts(&self, ple: &Row) -> bool {
        self.parties
            .as_ref()
            .is_none_or(|p| p.contains(get(ple, "party")))
            && self.templates.as_ref().is_none_or(|(parties, invoices)| {
                parties.contains(get(ple, "party")) || invoices.contains(get(ple, "against_voucher_no"))
            })
    }
}

/// `get_future_payments`: Payment Entry dan Journal Entry sesudah `report_date`.
fn future_payments(
    ctx: &mut Ctx<'_>,
    filters: &Row,
    account_type: &str,
    report_date: NaiveDate,
) -> Result<Futures> {
    let mut out = Futures::new();
    if !on(filters, "show_future_payments") {
        return Ok(out);
    }
    let party_type = if account_type == "Receivable" {
        "Customer"
    } else {
        "Supplier"
    };
    let later = |r: &Row| date(r, "posting_date").filter(|d| *d > report_date);
    let label = |reference: &str, day: NaiveDate| format!("{reference}/{day}");
    for entry in ctx
        .store
        .find("Payment Entry", &[("docstatus", Value::from(1))])?
    {
        let Some(day) = later(&entry) else {
            continue;
        };
        if get(&entry, "party_type") != party_type {
            continue;
        }
        let rate = num(
            &entry,
            if get(&entry, "payment_type") == "Receive" {
                "source_exchange_rate"
            } else {
                "target_exchange_rate"
            },
        );
        let parent = [("parent", Value::from(get(&entry, "name")))];
        for r in ctx.store.find("Payment Entry Reference", &parent)? {
            let amount = num(&r, "allocated_amount");
            let key = (
                get(&r, "reference_name").to_string(),
                get(&entry, "party").to_string(),
            );
            out.entry(key).or_default().push(Future {
                amount,
                base_amount: rate * amount,
                label: label(get(&entry, "reference_no"), day),
            });
        }
    }
    let party_filtered = !list(filters, "party").is_empty();
    for entry in ctx
        .store
        .find("Journal Entry", &[("docstatus", Value::from(1))])?
    {
        let Some(day) = later(&entry) else {
            continue;
        };
        let mut grouped: Vec<((String, String), f64, f64)> = Vec::new();
        let parent = [("parent", Value::from(get(&entry, "name")))];
        for r in ctx.store.find("Journal Entry Account", &parent)? {
            if get(&r, "party_type") != party_type || get(&r, "reference_name").is_empty() {
                continue;
            }
            let (own, other) = if account_type == "Receivable" {
                ("credit", "debit")
            } else {
                ("debit", "credit")
            };
            let account_currency = |side: &str| num(&r, &format!("{side}_in_account_currency"));
            let (amount, base) = if party_filtered {
                (
                    account_currency(own) - account_currency(other),
                    num(&r, own) - num(&r, other),
                )
            } else {
                (account_currency(own), num(&r, own))
            };
            let key = (
                get(&r, "reference_name").to_string(),
                get(&r, "party").to_string(),
            );
            match grouped.iter_mut().find(|g| g.0 == key) {
                Some(g) => {
                    g.1 += amount;
                    g.2 += base;
                }
                None => grouped.push((key, amount, base)),
            }
        }
        for (key, amount, base_amount) in grouped {
            if amount > 0.0 {
                out.entry(key).or_default().push(Future {
                    amount,
                    base_amount,
                    label: label(get(&entry, "cheque_no"), day),
                });
            }
        }
    }
    Ok(out)
}

/// Sisa voucher dan baris per termin.
struct Terms {
    rest: Balance,
    rows: Vec<Balance>,
}

/// `allocate_closing_to_term`: (nilai untuk termin, sisa voucher).
fn take(available: &mut f64, limit: f64) -> f64 {
    let value = available.min(limit);
    *available -= value;
    value
}

/// Pengaturan mata uang baris per termin.
struct Currencies<'a> {
    company: &'a str,
    in_party_currency: bool,
    use_account_currency: bool,
    historical: bool,
}

/// `allocate_outstanding_based_on_payment_terms`; `None` bila faktur tidak punya termin.
fn payment_terms(
    ctx: &mut Ctx<'_>,
    balance: &Balance,
    invoice: &Row,
    currencies: &Currencies<'_>,
) -> Result<Option<Terms>> {
    if on(invoice, "is_return") || !ctx.registry.has("Payment Schedule") {
        return Ok(None);
    }
    let mut schedule = ctx.store.find(
        "Payment Schedule",
        &[
            ("parent", Value::from(balance.voucher_no.as_str())),
            ("parenttype", Value::from(balance.voucher_type.as_str())),
        ],
    )?;
    if schedule.is_empty() {
        return Ok(None);
    }
    schedule.sort_by(|a, b| {
        let paid = if currencies.historical {
            std::cmp::Ordering::Equal
        } else {
            num(b, "paid_amount").total_cmp(&num(a, "paid_amount"))
        };
        paid.then_with(|| date(a, "due_date").cmp(&date(b, "due_date")))
    });
    let party_currency = get(invoice, "party_account_currency");
    let billing = get(invoice, "currency");
    let mut advance = num(invoice, "total_advance");
    if !currencies.use_account_currency && party_currency != currencies.company {
        advance *= num(invoice, "conversion_rate");
    }
    let mut rest = balance.clone();
    rest.paid -= advance;
    let in_party = currencies.in_party_currency
        && !(currencies.company == billing && currencies.company == party_currency)
        && billing == party_currency;
    let mut rows = Vec::new();
    for d in schedule {
        let (invoiced, mut paid) = if in_party {
            (num(&d, "payment_amount"), num(&d, "paid_amount"))
        } else {
            (num(&d, "base_payment_amount"), num(&d, "base_paid_amount"))
        };
        let mut discounted = num(&d, "discounted_amount");
        if currencies.historical {
            paid = 0.0;
            discounted = 0.0;
        }
        let description = match get(&d, "description") {
            "" => get(&d, "payment_term"),
            text => text,
        };
        let mut term = balance.clone();
        term.due_date = date(&d, "due_date");
        term.invoiced = invoiced;
        term.invoice_grand_total = balance.invoiced;
        term.payment_term = description.to_string();
        term.paid = paid + discounted;
        term.credit_note = 0.0;
        term.outstanding = invoiced - paid - discounted;
        if paid != 0.0 {
            rest.paid -= paid + discounted;
        }
        rows.push(term);
    }
    for term in &mut rows {
        if term.paid == 0.0 && rest.paid != 0.0 {
            term.paid = take(&mut rest.paid, term.outstanding);
            term.outstanding -= term.paid;
        }
        if term.outstanding != 0.0 && rest.credit_note != 0.0 {
            term.credit_note = take(&mut rest.credit_note, term.outstanding);
            term.outstanding -= term.credit_note;
        }
    }
    rows.sort_by_key(|t| t.due_date);
    Ok(Some(Terms { rest, rows }))
}

/// Penyusun baris laporan (`append_row` dan subtotal per pihak).
struct Output<'a> {
    filters: &'a Row,
    account_type: &'a str,
    company_currency: &'a str,
    age_as_on: NaiveDate,
    ranges: &'a [String],
    invoice_details: HashMap<String, Row>,
    sales_teams: HashMap<String, Vec<String>>,
    delivery_notes: HashMap<String, BTreeSet<String>>,
    party_details: HashMap<String, Row>,
    futures: Futures,
    totals: HashMap<String, Row>,
    previous_party: String,
    data: Vec<Row>,
}

impl Output<'_> {
    fn currency_fields(&self) -> Vec<String> {
        let mut fields: Vec<String> = ["invoiced", "paid", "credit_note", "outstanding"]
            .iter()
            .map(|f| (*f).to_string())
            .collect();
        fields.extend((0..=self.ranges.len() + 1).map(|i| format!("range{i}")));
        fields.push("future_amount".into());
        fields.push("remaining_balance".into());
        fields
    }

    fn add_to_total(&mut self, party: &str, row: &Row) {
        let fields = self.currency_fields();
        let total = self.totals.entry(party.to_string()).or_insert_with(|| {
            let mut total = Row::new();
            total.insert("party".into(), Value::from(party));
            total.insert("bold".into(), Value::from(1));
            for field in &fields {
                total.insert(field.clone(), number(0.0));
            }
            total
        });
        for field in &fields {
            let sum = num(total, field) + num(row, field);
            total.insert(field.clone(), number(sum));
        }
        total.insert(
            "currency".into(),
            row.get("currency").cloned().unwrap_or(Value::Null),
        );
    }

    fn append_subtotal(&mut self) {
        let Some(total) = self.totals.get(&self.previous_party).cloned() else {
            return;
        };
        self.data.push(total.clone());
        self.data.push(Row::new());
        if !on(self.filters, "in_party_currency") {
            self.add_to_total("Total", &total);
        }
    }

    /// `allocate_future_payments`.
    fn allocate_future(&mut self, b: &Balance, row: &mut Row) {
        if !on(self.filters, "show_future_payments") {
            return;
        }
        let in_party = on(self.filters, "in_party_currency");
        let mut remaining = b.outstanding;
        let mut future_amount = 0.0;
        let mut references: Vec<String> = Vec::new();
        let key = (b.voucher_no.clone(), b.party.clone());
        if let Some(futures) = self.futures.get_mut(&key) {
            for future in futures {
                let available = if in_party {
                    &mut future.amount
                } else {
                    &mut future.base_amount
                };
                if remaining != 0.0 && *available != 0.0 {
                    let amount = available.min(remaining);
                    future_amount += amount;
                    *available -= amount;
                    remaining = b.outstanding - future_amount;
                    references.push(future.label.clone());
                }
            }
        }
        row.insert("future_amount".into(), number(future_amount));
        row.insert("remaining_balance".into(), number(remaining));
        if !references.is_empty() {
            row.insert("future_ref".into(), Value::from(references.join(", ")));
        }
    }

    fn append(&mut self, ctx: &mut Ctx<'_>, b: &Balance) -> Result<()> {
        let mut row = Row::new();
        let text = |s: &str| if s.is_empty() { Value::Null } else { Value::from(s) };
        let day = |d: Option<NaiveDate>| d.map_or(Value::Null, |d| Value::from(d.to_string()));
        row.insert("voucher_type".into(), Value::from(b.voucher_type.as_str()));
        row.insert("voucher_no".into(), Value::from(b.voucher_no.as_str()));
        row.insert("party".into(), Value::from(b.party.as_str()));
        row.insert("party_type".into(), Value::from(b.party_type.as_str()));
        row.insert("party_account".into(), Value::from(b.account.as_str()));
        row.insert("posting_date".into(), day(b.posting_date));
        row.insert(
            "account_currency".into(),
            Value::from(b.account_currency.as_str()),
        );
        row.insert("cost_center".into(), text(&b.cost_center));
        row.insert("project".into(), text(&b.project));
        if on(self.filters, "show_remarks") {
            row.insert("remarks".into(), text(&b.remarks));
        }
        for (field, value) in [
            ("invoiced", b.invoiced),
            ("paid", b.paid),
            ("credit_note", b.credit_note),
            ("outstanding", b.outstanding),
            ("invoiced_in_account_currency", b.invoiced_ac),
            ("paid_in_account_currency", b.paid_ac),
            ("credit_note_in_account_currency", b.credit_note_ac),
            ("outstanding_in_account_currency", b.outstanding_ac),
            ("invoice_grand_total", b.invoice_grand_total),
        ] {
            row.insert(field.into(), number(value));
        }
        if b.due_date.is_some() {
            row.insert("due_date".into(), day(b.due_date));
            row.insert("payment_term".into(), text(&b.payment_term));
        }
        self.allocate_future(b, &mut row);
        self.set_invoice_details(b, &mut row);
        self.set_party_details(ctx, b, &mut row)?;
        let currency =
            if on(self.filters, "in_party_currency") || !get(self.filters, "party_account").is_empty() {
                b.account_currency.as_str()
            } else {
                self.company_currency
            };
        row.insert("currency".into(), Value::from(currency));
        // set_ageing
        let entry_date = match get(self.filters, "ageing_based_on") {
            "Due Date" => date(&row, "due_date").or(b.posting_date),
            "Supplier Invoice Date" => date(&row, "bill_date").or(b.posting_date),
            _ => b.posting_date,
        };
        let (age, buckets, total_due) = ageing(b.outstanding, entry_date, self.age_as_on, self.ranges);
        row.insert("age".into(), Value::from(age));
        for (i, value) in buckets.iter().enumerate() {
            row.insert(format!("range{i}"), number(*value));
        }
        row.insert("total_due".into(), number(total_due));
        if on(self.filters, "group_by_party") {
            self.add_to_total(&b.party, &row);
            if !self.previous_party.is_empty() && self.previous_party != b.party {
                self.append_subtotal();
            }
            self.previous_party.clone_from(&b.party);
        }
        self.data.push(row);
        Ok(())
    }

    fn set_invoice_details(&mut self, b: &Balance, row: &mut Row) {
        if let Some(details) = self.invoice_details.get_mut(&b.voucher_no) {
            // Seperti Python: baris termin membuang `due_date` faktur dari cache, sehingga baris kelebihan bayar
            // sesudahnya berumur dari tanggal posting.
            if b.due_date.is_some() {
                details.remove("due_date");
            }
            let fields: &[&str] = if self.account_type == "Receivable" && b.voucher_type == "Sales Invoice" {
                &["due_date", "po_no", "sales_partner", "is_return"]
            } else if b.voucher_type == "Journal Entry" || self.account_type == "Payable" {
                &["due_date", "bill_no", "bill_date", "is_return"]
            } else {
                &["due_date", "is_return"]
            };
            for f in fields {
                if let Some(v) = details.get(*f) {
                    row.insert((*f).into(), v.clone());
                }
            }
        }
        if b.voucher_type != "Sales Invoice" {
            return;
        }
        if let Some(notes) = self.delivery_notes.get(&b.voucher_no) {
            let joined = notes.iter().map(String::as_str).collect::<Vec<_>>().join(", ");
            row.insert("delivery_notes".into(), Value::from(joined));
        }
        if let Some(team) = self.sales_teams.get(&b.voucher_no) {
            row.insert("sales_person".into(), Value::from(team.join(", ")));
        }
    }

    fn set_party_details(&mut self, ctx: &mut Ctx<'_>, b: &Balance, row: &mut Row) -> Result<()> {
        let receivable = self.account_type == "Receivable";
        let party_doctype = if receivable { "Customer" } else { "Supplier" };
        if b.party.is_empty() || !ctx.registry.has(party_doctype) {
            return Ok(());
        }
        let details = match self.party_details.get(&b.party) {
            Some(details) => details.clone(),
            None => {
                let found = frappe_core::store::get(ctx.store, party_doctype, &b.party)?.unwrap_or_default();
                self.party_details.insert(b.party.clone(), found.clone());
                found
            }
        };
        let fields: &[&str] = if receivable {
            &[
                "customer_name",
                "territory",
                "customer_group",
                "customer_primary_contact",
            ]
        } else {
            &["supplier_name", "supplier_group"]
        };
        for f in fields {
            row.insert((*f).into(), details.get(*f).cloned().unwrap_or(Value::Null));
        }
        Ok(())
    }
}

/// Delivery Note per Sales Invoice (`build_delivery_note_map`).
fn delivery_note_map(
    ctx: &mut Ctx<'_>,
    invoices: &HashSet<String>,
) -> Result<HashMap<String, BTreeSet<String>>> {
    let mut out: HashMap<String, BTreeSet<String>> = HashMap::new();
    if ctx.registry.has("Sales Invoice Item") {
        for r in ctx.store.find("Sales Invoice Item", &[])? {
            let (parent, note) = (get(&r, "parent"), get(&r, "delivery_note"));
            if invoices.contains(parent) && !note.is_empty() {
                out.entry(parent.to_string())
                    .or_default()
                    .insert(note.to_string());
            }
        }
    }
    if ctx.registry.has("Delivery Note Item") {
        for r in ctx.store.find("Delivery Note Item", &[])? {
            let invoice = get(&r, "against_sales_invoice");
            if invoices.contains(invoice) {
                out.entry(invoice.to_string())
                    .or_default()
                    .insert(get(&r, "parent").to_string());
            }
        }
    }
    Ok(out)
}

fn run(ctx: &mut Ctx<'_>, filters: &Row, account_type: &str) -> Result<ReportResult> {
    unsupported(filters)?;
    let today = ctx.now().date();
    let report_date = date(filters, "report_date").unwrap_or(today);
    let age_as_on = match get(filters, "age_as_on") {
        "" | "Today" => today,
        _ => report_date,
    };
    let ranges = ranges(filters);
    let company = get(filters, "company").to_string();
    let currency = company_currency(ctx, &company)?;
    let precision = 2;
    let rounding = ctx.numbers.rounding;
    let invoice_doctype = if account_type == "Receivable" {
        "Sales Invoice"
    } else {
        "Purchase Invoice"
    };

    // get_invoice_details dan get_return_entries
    let mut invoice_details: HashMap<String, Row> = HashMap::new();
    let mut return_entries: HashMap<String, String> = HashMap::new();
    let issued = |r: &Row| date(r, "posting_date").is_some_and(|d| d <= report_date);
    if ctx.registry.has(invoice_doctype) {
        for r in ctx.store.find(
            invoice_doctype,
            &[
                ("company", Value::from(company.as_str())),
                ("docstatus", Value::from(1)),
            ],
        )? {
            if !issued(&r) {
                continue;
            }
            if on(&r, "is_return") && !on(&r, "update_outstanding_for_self") {
                return_entries.insert(get(&r, "name").to_string(), get(&r, "return_against").to_string());
            }
            invoice_details.insert(get(&r, "name").to_string(), r);
        }
    }
    for r in ctx.store.find(
        "Journal Entry",
        &[
            ("company", Value::from(company.as_str())),
            ("docstatus", Value::from(1)),
        ],
    )? {
        if issued(&r) && !get(&r, "bill_no").is_empty() {
            invoice_details.entry(get(&r, "name").to_string()).or_insert(r);
        }
    }

    // prepare_ple_query
    let party_account = get(filters, "party_account").to_string();
    let accounts: Vec<String> = ctx
        .store
        .find(
            "Account",
            &[
                ("account_type", Value::from(account_type)),
                ("company", Value::from(company.as_str())),
            ],
        )?
        .iter()
        .map(|a| get(a, "name").to_string())
        .collect();
    let parties = list(filters, "party");
    let party_filter = PartyFilter::of(ctx, filters, account_type)?;
    let persons = if account_type == "Receivable" {
        sales_person_records(ctx, filters)?
    } else {
        None
    };
    let partners = tree_filter(ctx, filters, "sales_partner", "Sales Partner")?;
    let partner_invoices: HashSet<String> = invoice_details
        .values()
        .filter(|r| partners.contains(get(r, "sales_partner")))
        .map(|r| get(r, "name").to_string())
        .collect();
    let cost_centers = with_children(ctx, "Cost Center", &list(filters, "cost_center"))?;
    let projects = list(filters, "project");
    let mut ple: Vec<Row> = ctx
        .store
        .find("Payment Ledger Entry", &[("delinked", Value::from(0))])?
        .into_iter()
        .filter(|r| {
            let inside = |values: &[String], v: &str| values.is_empty() || values.iter().any(|x| x == v);
            (company.is_empty() || get(r, "company") == company)
                && (get(filters, "finance_book").is_empty()
                    || get(r, "finance_book") == get(filters, "finance_book"))
                && (get(filters, "party_type").is_empty()
                    || get(r, "party_type") == get(filters, "party_type"))
                && inside(&parties, get(r, "party"))
                && if party_account.is_empty() {
                    accounts.is_empty() || accounts.iter().any(|a| a == get(r, "account"))
                } else {
                    get(r, "account") == party_account
                }
                && inside(&cost_centers, get(r, "cost_center"))
                && inside(&projects, get(r, "project"))
                && date(r, "posting_date").is_some_and(|d| d <= report_date)
                && (account_type != "Receivable" || get(r, "party_type") != "Employee")
                && party_filter.accepts(r)
        })
        .collect();
    let group_by_party = on(filters, "group_by_party");
    ple.sort_by(|a, b| {
        let dates = date(a, "posting_date").cmp(&date(b, "posting_date"));
        let parties = get(a, "party").cmp(get(b, "party"));
        if group_by_party {
            parties.then(dates)
        } else {
            dates.then(parties)
        }
    });

    let ignore_accounts = on(filters, "ignore_accounts");
    let key = |account: &str, vt: &str, vn: &str, party: &str| -> (String, String, String, String) {
        let account = if ignore_accounts { "" } else { account };
        (account.into(), vt.into(), vn.into(), party.into())
    };
    // init_voucher_balance
    let mut order: Vec<(String, String, String, String)> = Vec::new();
    let mut balances: HashMap<(String, String, String, String), Balance> = HashMap::new();
    for r in &ple {
        let k = key(
            get(r, "account"),
            get(r, "voucher_type"),
            get(r, "voucher_no"),
            get(r, "party"),
        );
        let entry = balances.entry(k.clone()).or_insert_with(|| {
            order.push(k.clone());
            Balance {
                voucher_type: get(r, "voucher_type").into(),
                voucher_no: get(r, "voucher_no").into(),
                party: get(r, "party").into(),
                account: get(r, "account").into(),
                posting_date: date(r, "posting_date"),
                account_currency: get(r, "account_currency").into(),
                cost_center: get(r, "cost_center").into(),
                remarks: get(r, "remarks").into(),
                ..Balance::default()
            }
        });
        if get(r, "voucher_type") == get(r, "against_voucher_type")
            && get(r, "voucher_no") == get(r, "against_voucher_no")
        {
            entry.cost_center = get(r, "cost_center").into();
            entry.project = get(r, "project").into();
        }
    }
    // update_voucher_balance
    let is_invoice = |vt: &str| vt == "Sales Invoice" || vt == "Purchase Invoice";
    let in_party_currency = on(filters, "in_party_currency");
    let use_account_currency = in_party_currency || !party_account.is_empty();
    for r in &ple {
        if let Some((customers, invoices)) = &persons {
            if !customers.contains(get(r, "party")) && !invoices.contains(get(r, "against_voucher_no")) {
                continue;
            }
        }
        if !partners.is_empty() && !partner_invoices.contains(get(r, "against_voucher_no")) {
            continue;
        }
        let against_type = get(r, "against_voucher_type");
        let against_no = get(r, "against_voucher_no");
        // Pembayaran ke nota retur dihitung ke faktur asalnya.
        let against_no = match return_entries.get(against_no) {
            Some(original) if is_invoice(against_type) && !original.is_empty() => original.clone(),
            _ => against_no.to_string(),
        };
        let k = key(get(r, "account"), against_type, &against_no, get(r, "party"));
        let k = if balances.contains_key(&k) {
            k
        } else {
            key(
                get(r, "account"),
                get(r, "voucher_type"),
                get(r, "voucher_no"),
                get(r, "party"),
            )
        };
        let Some(row) = balances.get_mut(&k) else {
            continue;
        };
        row.party_type = get(r, "party_type").into();
        let amount_ac = num(r, "amount_in_account_currency");
        let amount = if use_account_currency {
            amount_ac
        } else {
            num(r, "amount")
        };
        let voucher_type = get(r, "voucher_type");
        let voucher_no = get(r, "voucher_no");
        if num(r, "amount") > 0.0 {
            if matches!(voucher_type, "Journal Entry" | "Payment Entry")
                && voucher_no != get(r, "against_voucher_no")
                && against_type != "Payroll Entry"
            {
                row.paid -= amount;
                row.paid_ac -= amount_ac;
            } else {
                row.invoiced += amount;
                row.invoiced_ac += amount_ac;
            }
        } else if is_invoice(voucher_type) {
            let is_return = invoice_details
                .get(voucher_no)
                .is_some_and(|d| on(d, "is_return"));
            if row.voucher_no == voucher_no && voucher_no == get(r, "against_voucher_no") && !is_return {
                row.paid -= amount;
                row.paid_ac -= amount_ac;
            } else {
                row.credit_note -= amount;
                row.credit_note_ac -= amount_ac;
            }
        } else {
            row.paid -= amount;
            row.paid_ac -= amount_ac;
        }
    }

    // build_data
    let mut sales_teams: HashMap<String, Vec<String>> = HashMap::new();
    if on(filters, "show_sales_person") && ctx.registry.has("Sales Team") {
        for r in ctx
            .store
            .find("Sales Team", &[("parenttype", Value::from("Sales Invoice"))])?
        {
            sales_teams
                .entry(get(&r, "parent").to_string())
                .or_default()
                .push(get(&r, "sales_person").to_string());
        }
    }
    let delivery_notes = if on(filters, "show_delivery_notes") {
        let invoices: HashSet<String> = ple
            .iter()
            .filter(|r| is_invoice(get(r, "voucher_type")))
            .map(|r| get(r, "voucher_no").to_string())
            .collect();
        delivery_note_map(ctx, &invoices)?
    } else {
        HashMap::new()
    };
    let futures = future_payments(ctx, filters, account_type, report_date)?;
    let by_terms = on(filters, "based_on_payment_terms");
    let currencies = Currencies {
        company: &currency,
        in_party_currency,
        use_account_currency,
        historical: report_date < today,
    };
    let mut output = Output {
        filters,
        account_type,
        company_currency: &currency,
        age_as_on,
        ranges: &ranges,
        invoice_details,
        sales_teams,
        delivery_notes,
        party_details: HashMap::new(),
        futures,
        totals: HashMap::new(),
        previous_party: String::new(),
        data: Vec::new(),
    };
    let cutoff = 1.0 / 10f64.powi(precision as i32);
    for k in &order {
        let Some(balance) = balances.get(k) else {
            continue;
        };
        let mut b = balance.clone();
        b.outstanding = rounded(b.invoiced - b.paid - b.credit_note, precision, rounding);
        b.outstanding_ac = rounded(b.invoiced_ac - b.paid_ac - b.credit_note_ac, precision, rounding);
        b.invoice_grand_total = b.invoiced;
        if b.outstanding.abs() < cutoff || b.outstanding_ac.abs() < cutoff {
            continue;
        }
        let terms = match output.invoice_details.get(&b.voucher_no) {
            Some(invoice) if by_terms && is_invoice(&b.voucher_type) => {
                payment_terms(ctx, &b, invoice, &currencies)?
            }
            _ => None,
        };
        let Some(terms) = terms else {
            output.append(ctx, &b)?;
            continue;
        };
        for term in terms.rows.iter().filter(|t| t.outstanding > 0.0) {
            output.append(ctx, term)?;
        }
        // allocate_extra_payments_or_credits
        let mut rest = terms.rest;
        if rest.paid > 0.0 || rest.credit_note > 0.0 {
            rest.invoiced = 0.0;
            rest.outstanding = -rest.paid - rest.credit_note;
            output.append(ctx, &rest)?;
        }
    }
    if group_by_party {
        output.append_subtotal();
        if !output.data.is_empty() {
            let total = output.totals.get("Total").cloned().unwrap_or_default();
            output.data.push(total);
        }
    }
    Ok(ReportResult {
        columns: columns(account_type, &ranges, filters),
        result: output.data,
        ..ReportResult::default()
    })
}

fn columns(account_type: &str, ranges: &[String], filters: &Row) -> Vec<Column> {
    let mut columns = Vec::new();
    let mut add = |label: &str, fieldname: &str, fieldtype: &str, options: Option<&str>, width: u32| {
        let mut c = Column::new(fieldname, label, fieldtype);
        c.options = if fieldtype == "Currency" {
            Some("currency".into())
        } else {
            options.map(str::to_string)
        };
        c.width = Some(if fieldtype == "Date" { 90 } else { width });
        columns.push(c);
    };
    add("Posting Date", "posting_date", "Date", None, 120);
    add("Party Type", "party_type", "Link", Some("DocType"), 100);
    add("Party", "party", "Dynamic Link", Some("party_type"), 180);
    let label = match account_type {
        "Receivable" => "Receivable Account",
        "Payable" => "Payable Account",
        _ => "Party Account",
    };
    add(label, "party_account", "Link", Some("Account"), 180);
    if account_type == "Receivable" {
        add(
            "Customer Contact",
            "customer_primary_contact",
            "Link",
            Some("Contact"),
            120,
        );
    }
    add("Cost Center", "cost_center", "Data", None, 120);
    add("Project", "project", "Link", Some("Project"), 120);
    add("Voucher Type", "voucher_type", "Link", Some("DocType"), 120);
    add(
        "Voucher No",
        "voucher_no",
        "Dynamic Link",
        Some("voucher_type"),
        180,
    );
    add("Due Date", "due_date", "Date", None, 120);
    if account_type == "Payable" {
        add("Bill No", "bill_no", "Data", None, 120);
        add("Bill Date", "bill_date", "Date", None, 120);
    }
    if on(filters, "based_on_payment_terms") {
        add("Payment Term", "payment_term", "Data", None, 120);
        add(
            "Invoice Grand Total",
            "invoice_grand_total",
            "Currency",
            None,
            120,
        );
    }
    add("Invoiced Amount", "invoiced", "Currency", None, 120);
    add("Paid Amount", "paid", "Currency", None, 120);
    let note = if account_type == "Receivable" {
        "Credit Note"
    } else {
        "Debit Note"
    };
    add(note, "credit_note", "Currency", None, 120);
    add("Outstanding Amount", "outstanding", "Currency", None, 120);
    add("Age (Days)", "age", "Int", None, 80);
    for (i, range) in ageing_labels(ranges).iter().enumerate() {
        add(range, &format!("range{i}"), "Currency", None, 120);
    }
    add("Currency", "currency", "Link", Some("Currency"), 80);
    if on(filters, "show_future_payments") {
        add("Future Payment Ref", "future_ref", "Data", None, 120);
        add("Future Payment Amount", "future_amount", "Currency", None, 120);
        add("Remaining Balance", "remaining_balance", "Currency", None, 120);
    }
    if account_type == "Receivable" {
        add("Customer LPO", "po_no", "Data", None, 120);
        if on(filters, "show_delivery_notes") {
            add("Delivery Notes", "delivery_notes", "Data", None, 120);
        }
        add("Territory", "territory", "Link", Some("Territory"), 120);
        add(
            "Customer Group",
            "customer_group",
            "Link",
            Some("Customer Group"),
            120,
        );
        if on(filters, "show_sales_person") {
            add("Sales Person", "sales_person", "Data", None, 120);
        }
        if !list(filters, "sales_partner").is_empty() {
            add("Sales Partner", "sales_partner", "Data", None, 120);
        }
    } else {
        add(
            "Supplier Group",
            "supplier_group",
            "Link",
            Some("Supplier Group"),
            120,
        );
    }
    if on(filters, "show_remarks") {
        add("Remarks", "remarks", "Text", None, 200);
    }
    columns
}
