//! Membangkitkan struct DocType bawaan Frappe (FRM-10) dari `doctypes/*.json` (disalin dari frappe/frappe).

fn main() -> Result<(), frappe_meta::MetaError> {
    frappe_meta::codegen::run_build_script().map(|_| ())
}
