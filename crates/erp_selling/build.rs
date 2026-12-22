//! Membangkitkan struct DocType dari `doctypes/*.json` (disalin dengan `tools/sync_doctypes.py`).

fn main() -> Result<(), frappe_meta::MetaError> {
    frappe_meta::codegen::run_build_script().map(|_| ())
}
