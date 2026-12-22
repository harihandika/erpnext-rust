//! Siklus Draft -> Submit -> Update after submit -> Cancel -> Amend pada DocType submittable uji.

use frappe_core::document::{self, Controller};
use frappe_core::meta::serde::{Deserialize, Serialize};
use frappe_core::meta::serde_json::{self, json};
use frappe_core::meta::{ChildBase, DocBase, DocStatus, DocTypeInfo, value};
use frappe_core::{Ctx, Error, Registry, Result, test_store};

const ORDER: &str = r#"{"name": "Test Order", "module": "Test", "is_submittable": 1, "autoname": "TO-.#####",
  "fields": [
    {"fieldname": "customer", "fieldtype": "Data", "label": "Customer", "reqd": 1},
    {"fieldname": "remarks", "fieldtype": "Small Text", "allow_on_submit": 1},
    {"fieldname": "amended_from", "fieldtype": "Link", "options": "Test Order", "no_copy": 1},
    {"fieldname": "items", "fieldtype": "Table", "options": "Test Order Item"}]}"#;
const ITEM: &str = r#"{"name": "Test Order Item", "module": "Test", "istable": 1, "fields": [
    {"fieldname": "item", "fieldtype": "Data", "label": "Item", "reqd": 1},
    {"fieldname": "qty", "fieldtype": "Float", "label": "Qty", "non_negative": 1}]}"#;

macro_rules! doctype {
    ($name:ident, $doctype:literal, $child:literal, { $($body:tt)* }) => {
        #[derive(Debug, Default, Clone, Serialize, Deserialize)]
        #[serde(crate = "frappe_core::meta::serde")]
        struct $name {
            #[serde(flatten)]
            base: DocBase,
            $($body)*
        }
        impl DocTypeInfo for $name {
            const DOCTYPE: &'static str = $doctype;
            const MODULE: &'static str = "Test";
            const IS_CHILD: bool = $child;
            const IS_SINGLE: bool = false;
            const IS_SUBMITTABLE: bool = !$child;
            const IS_TREE: bool = false;
            fn base(&self) -> &DocBase {
                &self.base
            }
            fn base_mut(&mut self) -> &mut DocBase {
                &mut self.base
            }
        }
    };
}

doctype!(Order, "Test Order", false, {
    #[serde(default, with = "value::opt_string")]
    customer: Option<String>,
    #[serde(default, with = "value::opt_string")]
    remarks: Option<String>,
    #[serde(default, with = "value::opt_string")]
    amended_from: Option<String>,
    #[serde(default)]
    items: Vec<Item>,
});
doctype!(Item, "Test Order Item", true, {
    #[serde(flatten)]
    child: ChildBase,
    #[serde(default, with = "value::opt_string")]
    item: Option<String>,
    #[serde(default, with = "value::decimal")]
    qty: frappe_core::meta::rust_decimal::Decimal,
});
impl Controller for Order {}

fn order(customer: &str) -> Result<Order> {
    Ok(serde_json::from_value(
        json!({"customer": customer, "items": [{"item": "Pen", "qty": "2"}]}),
    )?)
}

fn kind(r: Result<()>) -> String {
    match r {
        Err(Error::Validation { kind, .. }) => kind.into_owned(),
        Err(e) => e.kind().to_string(),
        Ok(()) => "ok".into(),
    }
}

#[test]
fn submit_update_cancel_amend() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(&[ORDER, ITEM])?;
    let mut store = test_store(&reg)?; // PostgreSQL bila FRAPPE_TEST_PG_URL di-set
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");

    let mut o = order("ACME")?;
    document::insert(&mut ctx, &mut o)?;
    assert_eq!(
        (o.base.name.as_str(), o.base.docstatus),
        ("TO-00001", DocStatus::Draft)
    );

    document::submit(&mut ctx, &mut o)?;
    assert_eq!(
        o.items[0].base.docstatus,
        DocStatus::Submitted,
        "docstatus ikut ke baris anak"
    );

    o.remarks = Some("allowed".into());
    document::save(&mut ctx, &mut o)?;
    let mut changed = o.clone();
    changed.customer = Some("Other".into());
    assert_eq!(
        kind(document::save(&mut ctx, &mut changed)),
        "UpdateAfterSubmitError"
    );
    let mut back = o.clone();
    back.base.docstatus = DocStatus::Draft;
    assert_eq!(
        kind(document::save(&mut ctx, &mut back)),
        "DocstatusTransitionError"
    );
    assert_eq!(
        kind(document::delete::<Order>(&mut ctx, "TO-00001")),
        "ValidationError"
    );

    let mut draft_amend = document::amend(&ctx, &o)?;
    assert!(
        document::insert(&mut ctx, &mut draft_amend).is_err(),
        "amend butuh dokumen batal"
    );

    document::cancel(&mut ctx, &mut o)?;
    assert_eq!(o.base.docstatus, DocStatus::Cancelled);
    o.remarks = Some("after cancel".into());
    assert_eq!(
        kind(document::save(&mut ctx, &mut o)),
        "ValidationError",
        "Cannot edit cancelled document"
    );

    let mut a1 = document::amend(&ctx, &o)?;
    document::insert(&mut ctx, &mut a1)?;
    assert_eq!(a1.base.name, "TO-00001-1");
    assert_eq!(a1.amended_from.as_deref(), Some("TO-00001"));
    assert_eq!(a1.items.len(), 1);
    assert_ne!(
        a1.items[0].base.name, o.items[0].base.name,
        "baris anak mendapat nama baru"
    );

    document::submit(&mut ctx, &mut a1)?;
    document::cancel(&mut ctx, &mut a1)?;
    let mut a2 = document::amend(&ctx, &a1)?;
    document::insert(&mut ctx, &mut a2)?;
    assert_eq!(a2.base.name, "TO-00001-2");
    Ok(())
}

#[test]
fn child_rows_are_validated() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(&[ORDER, ITEM])?;
    let mut store = test_store(&reg)?; // PostgreSQL bila FRAPPE_TEST_PG_URL di-set
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");

    let mut o = order("ACME")?;
    o.items[0].qty = frappe_core::meta::rust_decimal::Decimal::NEGATIVE_ONE;
    assert_eq!(kind(document::insert(&mut ctx, &mut o)), "NonNegativeError");

    let mut o = order("ACME")?;
    o.items[0].item = None;
    match document::insert(&mut ctx, &mut o) {
        Err(Error::Mandatory { fields, .. }) => assert_eq!(fields, ["Row #1: Item"]),
        other => panic!("expected MandatoryError, got {other:?}"),
    }
    Ok(())
}
