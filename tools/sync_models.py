"""Siapkan model DocType (tugas `xxx-01-*`) di crate yang masih scaffold.

Pemakaian (dari folder erpnext-rust):
    python -I tools/sync_models.py <folder erpnext/erpnext>

Pembagian DocType ke crate mengikuti `tools/gen_plan.py`. Untuk tiap crate: JSON disalin ke `doctypes/`, lalu
`build.rs`, `Cargo.toml`, `src/lib.rs`, dan `tests/models.rs` ditulis. Crate yang sudah punya `doctypes/` hanya
ditambah JSON yang belum ada.
"""

import collections
import contextlib
import glob
import io
import json
import os
import re
import runpy
import shutil
import sys

erpnext = sys.argv[1]
sys.path.insert(0, "tools")
with contextlib.redirect_stdout(io.StringIO()):
    plan = runpy.run_path("tools/gen_plan.py")
dts, crate_of = plan["dts"], plan["DT_CRATE"]

files = {}
for path in glob.glob(os.path.join(erpnext, "*", "doctype", "*", "*.json")):
    with open(path, encoding="utf-8") as f:
        data = json.load(f)
    if isinstance(data, dict) and data.get("doctype") == "DocType":
        files[data["name"]] = path

wanted = collections.defaultdict(list)
for name in dts:
    if dts[name]["module"] != "Quality Management":
        wanted[crate_of[name]].append(name)

TEST = '''//! Semua DocType {crate} bisa dibuat tabelnya dan dibaca-tulis tanpa kehilangan nilai.

use {crate}::DOCTYPE_JSON;
use frappe_core::meta::serde_json::{{Value, json}};
use frappe_core::meta::{{DocType, FieldType}};
use frappe_core::{{Registry, Result, Row, test_store}};

fn sample(dt: &DocType) -> Row {{
    let mut row = Row::new();
    for (k, v) in [
        ("name", json!("sample")),
        ("docstatus", json!(0)),
        ("idx", json!(1)),
    ] {{
        row.insert(k.into(), v);
    }}
    for f in dt.value_fields().filter(|f| !f.is_virtual()) {{
        let value = match f.fieldtype {{
            FieldType::Check => json!(1),
            FieldType::Int => json!(42),
            FieldType::Float
            | FieldType::Currency
            | FieldType::Percent
            | FieldType::Rating
            | FieldType::Duration => json!(12.5),
            FieldType::Date => json!("2026-12-22"),
            FieldType::Datetime => json!("2026-12-22 10:20:30.000000"),
            FieldType::Time => json!("10:20:30.000000"),
            FieldType::Json => json!("{{}}"),
            _ => json!("teks"),
        }};
        row.insert(f.fieldname.clone(), value);
    }}
    row
}}

#[test]
fn every_doctype_round_trips() -> Result<()> {{
    let mut reg = Registry::default();
    reg.load_json(DOCTYPE_JSON)?;
    assert_eq!(reg.doctypes().count(), {count});
    let mut store = test_store(&reg)?; // PostgreSQL: tabel dibuat dari metadata
    let mut names: Vec<String> = reg.doctypes().map(|d| d.name.clone()).collect();
    names.sort();
    for name in names {{
        let dt = reg.get(&name)?;
        if dt.issingle || dt.is_virtual {{
            continue;
        }}
        let mut row = sample(dt);
        // `autoincrement`: kolom name bertipe bigint.
        let name_value = if dt.autoname.as_deref() == Some("autoincrement") {{
            row.insert("name".into(), json!(7));
            json!(7)
        }} else {{
            json!("sample")
        }};
        store.insert(&name, row.clone())?;
        let found = store.find(&name, &[("name", name_value)])?;
        for (key, value) in &row {{
            let got = found[0].get(key).unwrap_or(&Value::Null);
            // PostgreSQL mengembalikan numeric sebagai teks desimal (format `document::to_row`).
            let same = match value.as_f64() {{
                Some(a) => got.as_f64().or_else(|| got.as_str()?.parse().ok()) == Some(a),
                None => got == value,
            }};
            assert!(same, "{{name}}.{{key}}: {{value}} dibaca {{got}}");
        }}
    }}
    Ok(())
}}
'''

for crate, names in sorted(wanted.items()):
    root = os.path.join("crates", crate)
    dst = os.path.join(root, "doctypes")
    fresh = not os.path.isdir(dst)
    os.makedirs(dst, exist_ok=True)
    added = 0
    for name in names:
        target = os.path.join(dst, os.path.basename(files[name]))
        if not os.path.exists(target):
            shutil.copyfile(files[name], target)
            added += 1
    total = len(glob.glob(os.path.join(dst, "*.json")))
    print(crate, total, "baru" if fresh else f"+{added}")
    if not fresh:
        continue
    cargo = os.path.join(root, "Cargo.toml")
    with open(cargo, encoding="utf-8") as f:
        old = f.read()
    deps = re.search(r"\[dependencies\]\n(.*?)(\n\[|\Z)", old, re.S)
    deps = [line for line in deps.group(1).splitlines() if line.strip() and not line.startswith("frappe-meta")]
    description = re.search(r'^description = "(.*)"$', old, re.M).group(1)
    package = crate.replace("_", "-")
    with open(cargo, "w", encoding="utf-8", newline="\n") as f:
        f.write(
            f'[package]\nname = "{package}"\nversion.workspace = true\nedition.workspace = true\n'
            f"rust-version.workspace = true\nlicense.workspace = true\n"
            f'description = "{description}"\nbuild = "build.rs"\n\n[lints]\nworkspace = true\n\n'
            '[dependencies]\nfrappe-meta = { path = "../frappe_meta" }\n' + "\n".join(deps) + "\n\n"
            '[build-dependencies]\nfrappe-meta = { path = "../frappe_meta" }\n\n'
            '[dev-dependencies]\nfrappe-core = { path = "../frappe_core", features = ["postgres"] }\n'
        )
    shutil.copyfile("crates/erp_accounts_core/build.rs", os.path.join(root, "build.rs"))
    lib = os.path.join(root, "src", "lib.rs")
    with open(lib, encoding="utf-8") as f:
        source = f.read()
    header = []
    for line in source.splitlines():
        if not line.startswith("//!"):
            break
        if "_Scaffold" in line or line.startswith("//! DocType yang direncanakan") or line.startswith("//! - "):
            continue
        header.append(line)
    while header and header[-1] == "//!":
        header.pop()
    externs = [line for line in source.splitlines() if line.startswith("extern crate")]
    body = "\n".join(header) + (
        f"\n//!\n//! Struct {total} DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs`.\n\n"
        "/// Struct DocType hasil codegen.\npub mod doctypes {\n"
        '    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));\n}\n\npub use doctypes::*;\n'
    )
    if externs:
        body += "\n// Dipakai controller yang menyusul.\n" + "\n".join(externs) + "\n"
    with open(lib, "w", encoding="utf-8", newline="\n") as f:
        f.write(body)
    os.makedirs(os.path.join(root, "tests"), exist_ok=True)
    with open(os.path.join(root, "tests", "models.rs"), "w", encoding="utf-8", newline="\n") as f:
        f.write(TEST.format(crate=crate, count=total))
