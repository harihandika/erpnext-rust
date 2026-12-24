//! Pencocokan pihak Bank Transaction secara fuzzy (`auto_match_party.py`, ACC-04-035). Skor mengikuti
//! `rapidfuzz.fuzz.token_set_ratio` dengan `default_process`.

use std::collections::BTreeSet;

use frappe_core::meta::serde_json::Value;
use frappe_core::store::Row;
use frappe_core::{Ctx, Result};

use crate::common::{flag, text};

const CUTOFF: f64 = 80.0;

/// `default_process`: huruf kecil, selain huruf dan angka menjadi spasi.
fn tokens(value: &str) -> BTreeSet<String> {
    value
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect()
}

/// Panjang subsequence bersama terpanjang.
fn lcs(a: &[char], b: &[char]) -> usize {
    let mut row = vec![0; b.len() + 1];
    for x in a {
        let mut diagonal = 0;
        for (j, y) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = if x == y { diagonal + 1 } else { above.max(row[j]) };
            diagonal = above;
        }
    }
    row[b.len()]
}

fn score(distance: usize, total: usize) -> f64 {
    if total == 0 {
        return 100.0;
    }
    let ratio = |n: usize| f64::from(u32::try_from(n).unwrap_or(u32::MAX));
    100.0 * (1.0 - ratio(distance) / ratio(total))
}

/// `fuzz.token_set_ratio(query, choice)`.
pub fn token_set_ratio(query: &str, choice: &str) -> f64 {
    let (a, b) = (tokens(query), tokens(choice));
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let join = |set: Vec<&String>| set.into_iter().map(String::as_str).collect::<Vec<_>>().join(" ");
    let common = join(a.intersection(&b).collect());
    let (only_a, only_b) = (join(a.difference(&b).collect()), join(b.difference(&a).collect()));
    if !common.is_empty() && (only_a.is_empty() || only_b.is_empty()) {
        return 100.0;
    }
    let (x, y): (Vec<char>, Vec<char>) = (only_a.chars().collect(), only_b.chars().collect());
    let shared = common.chars().count();
    let space = usize::from(shared > 0);
    let (len_x, len_y) = (shared + space + x.len(), shared + space + y.len());
    let distance = x.len() + y.len() - 2 * lcs(&x, &y);
    let mut best = score(distance, len_x + len_y);
    if shared > 0 {
        best = best
            .max(score(space + x.len(), shared + len_x))
            .max(score(space + y.len(), shared + len_y));
    }
    best
}

/// Hasil satu daftar pihak: (nama terpilih, berhenti mencari).
fn pick(query: &str, parties: &[(String, String)]) -> (Option<String>, bool) {
    let mut scored: Vec<(f64, &str)> = parties
        .iter()
        .map(|(name, title)| (token_set_ratio(query, title), name.as_str()))
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    let Some(&(first, name)) = scored.first() else {
        return (None, false);
    };
    if scored.len() == 1 {
        return ((first > CUTOFF).then(|| name.to_string()), true);
    }
    if first > CUTOFF {
        // dua kecocokan setara tidak bisa dibedakan
        if (first - scored[1].0).abs() < f64::EPSILON {
            return (None, true);
        }
        return (Some(name.to_string()), true);
    }
    (None, false)
}

/// `AutoMatchbyPartyNameDescription`: (party_type, party).
pub(crate) fn match_party(
    ctx: &mut Ctx<'_>,
    name: &str,
    description: &str,
    deposit: bool,
) -> Result<Option<(String, String)>> {
    if name.is_empty() && description.is_empty() {
        return Ok(None);
    }
    // urutan dari yang paling mungkin membayar (deposit) atau dibayar
    let order = if deposit {
        ["Customer", "Supplier", "Employee"]
    } else {
        ["Supplier", "Employee", "Customer"]
    };
    for kind in order {
        if !ctx.registry.has(kind) {
            continue;
        }
        let field = format!("{}_name", kind.to_lowercase());
        let parties: Vec<(String, String)> = ctx
            .store
            .find(kind, &[])?
            .iter()
            .filter(|row: &&Row| {
                if kind == "Employee" {
                    text(row, "status") == "Active"
                } else {
                    !flag(row, "disabled")
                }
            })
            .filter_map(|row| {
                let title = row.get(&field).and_then(Value::as_str)?;
                Some((text(row, "name").to_string(), title.to_string()))
            })
            .collect();
        for query in [name, description] {
            if query.is_empty() {
                continue;
            }
            let (found, stop) = pick(query, &parties);
            if found.is_some() || stop {
                return Ok(found.map(|party| (kind.to_string(), party)));
            }
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::token_set_ratio;

    #[test]
    fn scores_like_rapidfuzz() {
        assert_eq!(token_set_ratio("PT. Sumber Jaya", "sumber jaya pt"), 100.0);
        assert_eq!(token_set_ratio("TRSF Budi Santoso 123", "Budi Santoso"), 100.0);
        // tanpa token bersama: indel "abcd" vs "abce" = 2 dari 8
        assert_eq!(token_set_ratio("abcd", "abce"), 75.0);
        assert_eq!(token_set_ratio("", "abc"), 0.0);
    }
}
