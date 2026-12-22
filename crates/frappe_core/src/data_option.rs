//! Pemeriksa nilai untuk opsi field Data. Port pola di `frappe/utils/__init__.py`.

/// `split_emails`: dipisah koma atau baris baru, kecuali di dalam tanda kutip.
fn split_emails(text: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut quoted = false;
    for c in text.chars() {
        match c {
            '"' => quoted = !quoted,
            ',' | '\n' | '\r' if !quoted => {
                out.push(String::new());
                continue;
            }
            _ => {}
        }
        if let Some(last) = out.last_mut() {
            last.push(c);
        }
    }
    out.iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// `EMAIL_MATCH_PATTERN` (tanpa membedakan huruf besar).
fn email_address(addr: &str) -> bool {
    let Some((local, domain)) = addr.rsplit_once('@') else {
        return false;
    };
    let atom = |c: char| c.is_ascii_alphanumeric() || "!#$%&'*+/=?^_`{|}~-".contains(c);
    let label = |l: &str| {
        !l.is_empty()
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    };
    local.split('.').all(|p| !p.is_empty() && p.chars().all(atom))
        && domain.contains('.')
        && domain.split('.').all(label)
}

/// Alamat pertama yang tidak sah (`validate_email_address`), mis. `Nama <a@b.com>` sah.
pub(crate) fn invalid_email(text: &str) -> Option<String> {
    split_emails(text).into_iter().find_map(|piece| {
        let addr = match (piece.rfind('<'), piece.rfind('>')) {
            (Some(a), Some(b)) if a < b => piece[a + 1..b].trim().to_string(),
            _ => piece.clone(),
        };
        (!addr.contains("undisclosed-recipient") && !email_address(&addr)).then_some(piece)
    })
}

/// `PERSON_NAME_PATTERN`: `^[\w][\w\'\-]*( \w[\w\'\-]*)*$`.
pub(crate) fn person_name(name: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    !name.is_empty()
        && name.split(' ').all(|part| {
            part.chars().next().is_some_and(word) && part.chars().all(|c| word(c) || c == '\'' || c == '-')
        })
}

/// `PHONE_NUMBER_PATTERN`: `([0-9\ \+\_\-\,\.\*\#\(\)]){1,20}$` dengan `match` (harus dari awal).
pub(crate) fn phone(number: &str) -> bool {
    !number.is_empty()
        && number.chars().count() <= 20
        && number
            .chars()
            .all(|c| c.is_ascii_digit() || " +_-,.*#()".contains(c))
}

fn scheme(url: &str) -> Option<(String, &str)> {
    let (scheme, rest) = url.split_once(':')?;
    let ok = scheme.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c));
    ok.then(|| (scheme.to_ascii_lowercase(), rest))
}

/// `validate_url`: ada skema dan isi, atau path yang diawali `/`.
pub(crate) fn url(text: &str) -> bool {
    text.starts_with('/') || scheme(text).is_some_and(|(_, rest)| !rest.trim_start_matches('/').is_empty())
}

/// `has_unsafe_url_scheme`.
pub(crate) fn unsafe_url(text: &str) -> bool {
    // `urlparse` membuang spasi/kontrol di awal dan tab/baris baru di mana pun.
    let clean: String = text
        .trim_start_matches(|c: char| c <= ' ')
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .collect();
    scheme(&clean).is_some_and(|(s, _)| matches!(s.as_str(), "javascript" | "vbscript" | "data"))
}

/// `is_valid_iban`: ISO 7064 mod 97 dan panjang per negara tidak dicek di sini.
pub(crate) fn iban(text: &str) -> bool {
    let iban: Vec<char> = text
        .chars()
        .filter(|c| *c != ' ')
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if iban.len() < 5 || !iban.iter().all(char::is_ascii_alphanumeric) {
        return false;
    }
    let remainder = iban[4..].iter().chain(&iban[..4]).fold(0u32, |acc, c| {
        let v = c.to_digit(36).unwrap_or(0);
        (acc * if v >= 10 { 100 } else { 10 } + v) % 97
    });
    remainder == 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_match_frappe() {
        assert!(invalid_email("a@b.com, Budi <budi@x.co.id>").is_none());
        assert!(invalid_email("\"Santoso, Budi\" <b@x.io>").is_none());
        assert_eq!(invalid_email("a@b").as_deref(), Some("a@b"));
        assert!(invalid_email("a@b.com,salah").is_some());
        assert!(person_name("O'Brien Budi-Santoso"));
        assert!(!person_name("Budi  Santoso"));
        assert!(!person_name("<script>"));
        assert!(phone("+62 (21) 555-0101"));
        assert!(!phone("abc"));
        assert!(url("https://frappe.io") && url("/files/a.png"));
        assert!(!url("frappe.io"));
        assert!(unsafe_url(" JavaScript:alert(1)"));
        assert!(!unsafe_url("https://x"));
        assert!(iban("GB82 WEST 1234 5698 7654 32"));
        assert!(!iban("GB82 WEST 1234 5698 7654 33"));
    }
}
