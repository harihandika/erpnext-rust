//! Uji parser dan codegen terhadap semua DocType ERPNext asli.
//!
//! Butuh salinan ERPNext. Lokasinya dibaca dari `ERPNEXT_SRC` (folder repo ERPNext), atau default
//! `../erpnext` di sebelah folder `erpnext-rust`. Bila tidak ada (mis. di CI), tes dilewati.

use std::path::PathBuf;

use frappe_meta::{FieldType, codegen, load_dir};

fn erpnext_app_dir() -> Option<PathBuf> {
    let repo = std::env::var_os("ERPNEXT_SRC")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../erpnext"));
    let app = repo.join("erpnext");
    app.join("modules.txt").exists().then_some(app)
}

#[test]
fn parses_and_generates_all_erpnext_doctypes() {
    let Some(app) = erpnext_app_dir() else {
        eprintln!("ERPNext tidak ditemukan; tes dilewati (set ERPNEXT_SRC)");
        return;
    };
    let doctypes = load_dir(&app).expect("semua DocType ERPNext harus terbaca");
    assert_eq!(doctypes.len(), 537, "jumlah DocType berbeda dari hasil survei");

    let unknown: Vec<String> = doctypes
        .iter()
        .flat_map(|dt| dt.fields.iter().map(move |f| (dt, f)))
        .filter_map(|(dt, f)| match &f.fieldtype {
            FieldType::Other(t) => Some(format!("{}.{}: {t}", dt.name, f.fieldname)),
            _ => None,
        })
        .collect();
    assert!(unknown.is_empty(), "tipe field tidak dikenal: {unknown:?}");

    let children = doctypes.iter().filter(|d| d.istable).count();
    let submittable = doctypes.iter().filter(|d| d.is_submittable).count();
    assert_eq!((children, submittable), (256, 84));

    let code = codegen::generate(&doctypes);
    syn::parse_file(&code).expect("kode hasil codegen untuk semua DocType harus valid");
}
