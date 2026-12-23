//! Validasi Serial No Series dan Batch Number Series di Item (STK-04-053). Port `stock/doctype/item/item_series.py`.
//!
//! [`series_problems`] mengembalikan daftar masalah persis seperti `ItemSeries.problems` (teks HTML sama); golden
//! test: `tools/golden/item_series.py`.
//!
//! Beda kecil: `\w` Python (Unicode) didekati dengan `char::is_alphanumeric` atau `_`.

use frappe_core::meta::{DocType, FieldType};

/// `naming_series_variables` di `hooks.py` ERPNext (variabel yang punya parser sendiri).
pub const NAMING_SERIES_VARIABLES: &[&str] = &["FY", "TFY", "ABBR", "MM", "DD", "YY", "YYYY", "JJJ", "WW"];

const DATE_PARTS: &[&str] = &["YY", "MM", "DD", "YYYY", "JJJ", "WW", "timestamp"];

/// `frappe.model.default_fields`.
const DEFAULT_FIELDS: &[&str] = &[
    "doctype",
    "name",
    "owner",
    "creation",
    "modified",
    "modified_by",
    "docstatus",
    "idx",
];

/// `frappe.model.data_fieldtypes`.
const DATA_FIELDTYPES: &[&str] = &[
    "Currency",
    "Int",
    "Long Int",
    "Float",
    "Percent",
    "Check",
    "Small Text",
    "Long Text",
    "Code",
    "Text Editor",
    "Markdown Editor",
    "HTML Editor",
    "Date",
    "Datetime",
    "Time",
    "Text",
    "Data",
    "Link",
    "Dynamic Link",
    "Password",
    "Select",
    "Rating",
    "Read Only",
    "Attach",
    "Attach Image",
    "Signature",
    "Color",
    "Barcode",
    "Geolocation",
    "Duration",
    "Icon",
    "Phone",
    "Autocomplete",
    "JSON",
];

/// Field seri di Item, DocType tujuan, dan contoh prefiks (`SERIES_FIELDS`).
pub const SERIES_FIELDS: &[(&str, &str, &str)] = &[
    ("serial_no_series", "Serial No", "SN-"),
    ("batch_number_series", "Batch", "BATCH-"),
];

fn bold(text: &str) -> String {
    format!("<strong>{text}</strong>")
}

fn allowed(c: char) -> bool {
    c.is_alphanumeric() || "_- /.#{}".contains(c)
}

/// Potongan `#+` berurutan (`re.findall(r"#+", text)`).
fn hash_runs(text: &str) -> Vec<String> {
    let mut runs = Vec::new();
    let mut current = String::new();
    for c in text.chars() {
        if c == '#' {
            current.push(c);
        } else if !current.is_empty() {
            runs.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        runs.push(current);
    }
    runs
}

/// `re.split(r"(#+)", part)` tanpa potongan kosong.
fn split_hashes(part: &str) -> Vec<String> {
    let mut pieces = Vec::new();
    let mut current = String::new();
    let mut in_hash = false;
    for c in part.chars() {
        let hash = c == '#';
        if hash != in_hash && !current.is_empty() {
            pieces.push(std::mem::take(&mut current));
        }
        in_hash = hash;
        current.push(c);
    }
    if !current.is_empty() {
        pieces.push(current);
    }
    pieces
}

/// `re.findall(r"\{([^{}]+)\}", part)` beserta posisi kurung (untuk `re.split`).
fn braced(part: &str) -> Vec<(usize, usize, String)> {
    let mut found = Vec::new();
    let chars: Vec<(usize, char)> = part.char_indices().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].1 == '{' {
            let mut j = i + 1;
            while j < chars.len() && chars[j].1 != '{' && chars[j].1 != '}' {
                j += 1;
            }
            if j < chars.len() && chars[j].1 == '}' && j > i + 1 {
                let start = chars[i].0;
                let end = chars[j].0 + 1;
                found.push((start, end, part[start + 1..end - 1].to_string()));
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
    found
}

/// `re.split(r"(\{[^{}]+\})", part)` tanpa potongan kosong, digabung dengan titik.
fn split_joined_field_part(part: &str) -> String {
    let mut pieces = Vec::new();
    let mut last = 0;
    for (start, end, _) in braced(part) {
        pieces.push(&part[last..start]);
        pieces.push(&part[start..end]);
        last = end;
    }
    pieces.push(&part[last..]);
    pieces.retain(|p| !p.is_empty());
    pieces.join(".")
}

/// `difflib.SequenceMatcher(None, a, b).ratio()` (tanpa junk; autojunk hanya berlaku untuk teks >= 200).
fn ratio(a: &[char], b: &[char]) -> f64 {
    let total = a.len() + b.len();
    if total == 0 {
        return 1.0;
    }
    let mut matches = 0;
    let mut queue = vec![(0, a.len(), 0, b.len())];
    while let Some((alo, ahi, blo, bhi)) = queue.pop() {
        let (mut best_i, mut best_j, mut best) = (alo, blo, 0);
        let mut lengths = vec![0usize; b.len() + 1];
        for (i, ca) in a.iter().enumerate().take(ahi).skip(alo) {
            let mut next = vec![0usize; b.len() + 1];
            for (j, cb) in b.iter().enumerate().take(bhi).skip(blo) {
                if ca == cb {
                    let k = lengths[j] + 1;
                    next[j + 1] = k;
                    if k > best {
                        (best_i, best_j, best) = (i + 1 - k, j + 1 - k, k);
                    }
                }
            }
            lengths = next;
        }
        if best > 0 {
            matches += best;
            if alo < best_i && blo < best_j {
                queue.push((alo, best_i, blo, best_j));
            }
            if best_i + best < ahi && best_j + best < bhi {
                queue.push((best_i + best, ahi, best_j + best, bhi));
            }
        }
    }
    2.0 * matches as f64 / total as f64
}

/// `difflib.get_close_matches(word, possibilities, n=1)`.
fn close_match<'p>(word: &str, possibilities: &[&'p str]) -> Option<&'p str> {
    let word: Vec<char> = word.chars().collect();
    let mut best: Option<(f64, &str)> = None;
    for &candidate in possibilities {
        let chars: Vec<char> = candidate.chars().collect();
        let score = ratio(&chars, &word);
        if score < 0.6 {
            continue;
        }
        let better = best.is_none_or(|(s, c)| score > s || (score == s && candidate > c));
        if better {
            best = Some((score, candidate));
        }
    }
    best.map(|(_, c)| c)
}

fn has_field(meta: &DocType, fieldname: &str) -> bool {
    meta.field(fieldname).is_some()
}

fn check_field_exists(meta: &DocType, fieldname: &str, problems: &mut Vec<String>) {
    if has_field(meta, fieldname) || DEFAULT_FIELDS.contains(&fieldname) {
        return;
    }
    let mut message = format!(
        "{} is not a field of {}, so it would be left blank.",
        bold(&format!("{{{fieldname}}}")),
        meta.name
    );
    let alias = match fieldname {
        "item_code" => Some("item"),
        "item" => Some("item_code"),
        _ => None,
    };
    let suggestion = match alias.filter(|a| has_field(meta, a)) {
        Some(alias) => Some(alias),
        None => {
            let mut columns: Vec<&str> = DEFAULT_FIELDS[1..].to_vec();
            columns.extend(
                meta.fields
                    .iter()
                    .filter(|f| DATA_FIELDTYPES.contains(&f.fieldtype.as_str()))
                    .map(|f| f.fieldname.as_str()),
            );
            if meta.istable {
                columns.extend(["parent", "parentfield", "parenttype"]);
            }
            close_match(fieldname, &columns)
        }
    };
    if let Some(suggestion) = suggestion {
        message.push_str(&format!(" Did you mean {}?", bold(&format!("{{{suggestion}}}"))));
    }
    problems.push(message);
}

fn is_meaningful(part: &str) -> bool {
    DATE_PARTS.contains(&part)
        || part.starts_with('{')
        || NAMING_SERIES_VARIABLES.contains(&part)
        || part.chars().any(char::is_alphanumeric)
}

/// Masalah pada `series` untuk DocType `target` (`ItemSeries.validate` tanpa `throw`).
pub fn series_problems(target: &DocType, series: &str, sample_prefix: &str) -> Vec<String> {
    let parts: Vec<&str> = series.split('.').filter(|p| !p.is_empty()).collect();
    let mut problems = Vec::new();
    // check_characters
    let mut invalid: Vec<char> = series.chars().filter(|c| !allowed(*c)).collect();
    invalid.sort_unstable();
    invalid.dedup();
    if !invalid.is_empty() {
        let list: Vec<String> = invalid.iter().map(|c| bold(&c.to_string())).collect();
        problems.push(format!(
            "It contains {}, which cannot be used. Use only letters, numbers, spaces and {}.",
            list.join(", "),
            bold("- / . # { }")
        ));
    }
    // check_number_parts
    let runs = hash_runs(series);
    let joined: Vec<&str> = parts
        .iter()
        .copied()
        .filter(|p| p.contains('#') && !p.trim_matches('#').is_empty())
        .collect();
    if let Some(first) = joined.first() {
        let split: Vec<String> = parts.iter().flat_map(|p| split_hashes(p)).collect();
        problems.push(format!(
            "The running number {} must be separated from the text next to it by a dot (.). Write it as {}.",
            bold(hash_runs(first).first().map_or("", String::as_str)),
            bold(&split.join("."))
        ));
    }
    if runs.len() > 1 {
        let list: Vec<String> = runs.iter().map(|r| bold(r)).collect();
        problems.push(format!(
            "It has more than one running number ({}), but only the first one is used. Keep only one.",
            list.join(", ")
        ));
    }
    // check_field_parts
    for part in &parts {
        if !part.contains('{') && !part.contains('}') {
            continue;
        }
        if part.matches('{').count() != part.matches('}').count() {
            problems.push(format!(
                "{} is missing an opening {{ or a closing }}.",
                bold(part)
            ));
            continue;
        }
        let whole = braced(part)
            .first()
            .is_some_and(|(start, end, _)| *start == 0 && *end == part.len());
        if !whole {
            problems.push(format!(
                "{} must be on its own between dots, otherwise it is left blank. Write it as {}.",
                bold(part),
                bold(&split_joined_field_part(part))
            ));
        }
        for (_, _, fieldname) in braced(part) {
            check_field_exists(target, fieldname.trim(), &mut problems);
        }
    }
    // check_prefix
    if problems.is_empty() {
        let mut normalized = series.to_string();
        if !normalized.contains('#') {
            normalized.push_str(".#####");
        }
        let parts: Vec<&str> = normalized.split('.').filter(|p| !p.is_empty()).collect();
        if let Some(index) = parts.iter().position(|p| p.starts_with('#')) {
            if !parts[..index].iter().any(|p| is_meaningful(p)) {
                let number = parts[index];
                let sample = format!(
                    "{}{}{}",
                    parts[..index].concat(),
                    "0".repeat(number.chars().count().saturating_sub(1)),
                    1
                );
                problems.push(format!(
                    "There are no letters or numbers before the running number, so every {} would look like {} for every item. Add a prefix before it, for example {}.",
                    target.name,
                    bold(&sample),
                    bold(&format!("{sample_prefix}.{number}"))
                ));
            }
        }
    }
    problems
}

/// Bagian dan tab tempat field berada (`get_field_location`).
pub fn field_location<'m>(meta: &'m DocType, fieldname: &str) -> (&'m str, &'m str) {
    let (mut section, mut tab) = ("", "");
    for f in &meta.fields {
        match f.fieldtype {
            FieldType::TabBreak => {
                tab = f.label.as_deref().unwrap_or("");
                section = "";
            }
            FieldType::SectionBreak => {
                if let Some(label) = f.label.as_deref().filter(|l| !l.is_empty()) {
                    section = label;
                }
            }
            _ if f.fieldname == fieldname => break,
            _ => {}
        }
    }
    (section, tab)
}

/// Pesan error lengkap (`ItemSeries.throw`) untuk field seri Item.
pub fn problems_message(item_meta: &DocType, fieldname: &str, series: &str, problems: &[String]) -> String {
    let label = item_meta
        .field(fieldname)
        .and_then(|f| f.label.as_deref())
        .unwrap_or(fieldname);
    let (section, tab) = field_location(item_meta, fieldname);
    let mut message = format!(
        "Please correct {} in the {} section of the {} tab. {} has these problems:",
        bold(label),
        bold(section),
        bold(tab),
        bold(series)
    );
    message.push_str("<ul>");
    for problem in problems {
        message.push_str(&format!("<li>{problem}</li>"));
    }
    message.push_str("</ul>");
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn difflib_ratio() {
        let r = |a: &str, b: &str| ratio(&a.chars().collect::<Vec<_>>(), &b.chars().collect::<Vec<_>>());
        assert!((r("abcd", "bcde") - 0.75).abs() < 1e-12);
        assert!((r("item_cod", "item_code") - 16.0 / 17.0).abs() < 1e-12);
        assert_eq!(close_match("itme", &["item", "time"]), Some("time"));
        assert_eq!(split_hashes("AB##C#"), ["AB", "##", "C", "#"]);
        assert_eq!(split_joined_field_part("X{a}Y"), "X.{a}.Y");
    }
}
