//! Struct hasil codegen bisa membaca dan menulis dokumen dalam format REST API Frappe.

use erp_quality::{DOCTYPES, QualityGoal, QualityGoalObjective, QualityProcedure};
use frappe_meta::{DocStatus, DocTypeInfo};

/// Bentuk dokumen seperti yang dikembalikan `GET /api/resource/Quality Goal/<name>` di ERPNext.
const GOAL_JSON: &str = r#"{
    "name": "Reduce Returns",
    "owner": "Administrator",
    "creation": "2026-12-01 09:30:00.123456",
    "modified": "2026-12-02 10:00:00",
    "modified_by": "Administrator",
    "docstatus": 0,
    "idx": 0,
    "goal": "Reduce Returns",
    "frequency": "Monthly",
    "date": "1",
    "procedure": "Returns Handling",
    "doctype": "Quality Goal",
    "objectives": [
        {"name": "a1b2c3", "parent": "Reduce Returns", "parentfield": "objectives",
         "parenttype": "Quality Goal", "idx": 1, "objective": "Return rate under 2%",
         "target": "2", "uom": "Percent", "doctype": "Quality Goal Objective"}
    ]
}"#;

#[test]
fn reads_api_document_with_child_rows() {
    let goal: QualityGoal = serde_json::from_str(GOAL_JSON).expect("dokumen API terbaca");
    assert_eq!(goal.base.name, "Reduce Returns");
    assert_eq!(goal.base.docstatus, DocStatus::Draft);
    assert_eq!(goal.frequency.as_deref(), Some("Monthly"));
    assert_eq!(goal.procedure.as_deref(), Some("Returns Handling"));
    assert!(goal.base.creation.is_some());

    let row: &QualityGoalObjective = goal.objectives.first().expect("satu baris objective");
    assert_eq!(row.child.parent.as_deref(), Some("Reduce Returns"));
    assert_eq!(row.child.parentfield.as_deref(), Some("objectives"));
    assert_eq!(row.base.idx, 1);
    assert_eq!(row.objective.as_deref(), Some("Return rate under 2%"));
}

#[test]
fn round_trips_without_losing_values() {
    let goal: QualityGoal = serde_json::from_str(GOAL_JSON).expect("parse");
    let text = serde_json::to_string(&goal).expect("serialize");
    let again: QualityGoal = serde_json::from_str(&text).expect("parse ulang");
    assert_eq!(goal, again);
    let v: serde_json::Value = serde_json::from_str(&text).expect("json");
    assert_eq!(v["creation"], "2026-12-01 09:30:00.123456");
    assert_eq!(v["objectives"][0]["parenttype"], "Quality Goal");
}

#[test]
fn exposes_doctype_info() {
    assert_eq!(DOCTYPES.len(), 16);
    assert_eq!(QualityGoal::DOCTYPE, "Quality Goal");
    assert_eq!(QualityGoal::table_name(), "tabQuality Goal");
    const {
        assert!(QualityGoalObjective::IS_CHILD);
        assert!(QualityProcedure::IS_TREE);
        assert!(!QualityGoal::IS_SUBMITTABLE);
    }
}
