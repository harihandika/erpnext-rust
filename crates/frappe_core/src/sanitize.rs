//! Sanitasi HTML isi Comment. Lebih ketat dari `frappe.utils.sanitize_html`: hanya tag format dasar tanpa
//! atribut (kecuali `href` yang aman pada `a`); selain itu tanda `<` di-escape sehingga tampil sebagai teks.

const ALLOWED: &[&str] = &[
    "a",
    "b",
    "blockquote",
    "br",
    "code",
    "div",
    "em",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "hr",
    "i",
    "li",
    "ol",
    "p",
    "pre",
    "s",
    "span",
    "strong",
    "sub",
    "sup",
    "table",
    "tbody",
    "td",
    "th",
    "thead",
    "tr",
    "u",
    "ul",
];

/// Posisi `>` penutup tag, melewati nilai atribut yang diberi kutip.
fn tag_end(s: &str) -> Option<usize> {
    let mut quote = None;
    for (i, c) in s.char_indices() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), _) if c == q => quote = None,
            (None, '>') => return Some(i),
            (None, '<') => return None,
            _ => {}
        }
    }
    None
}

/// Nilai `href` yang skemanya aman (http, https, mailto, atau path relatif).
fn safe_href(attributes: &str) -> Option<String> {
    let lower = attributes.to_ascii_lowercase();
    let start = lower.find("href=")? + 5;
    let quote = attributes[start..]
        .chars()
        .next()
        .filter(|c| matches!(c, '"' | '\''))?;
    let value = attributes[start + 1..].split(quote).next()?;
    let lower = value.to_ascii_lowercase();
    let safe = ["http://", "https://", "mailto:", "/", "#"]
        .iter()
        .any(|p| lower.starts_with(p));
    safe.then(|| {
        value
            .replace('"', "&quot;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    })
}

pub(crate) fn comment_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        let closing = rest.starts_with('/');
        let body = &rest[usize::from(closing)..];
        let name: String = body
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .collect::<String>()
            .to_ascii_lowercase();
        let after = &body[name.len()..];
        let boundary = after.starts_with(['>', '/', ' ', '\t', '\n', '\r']);
        match tag_end(after) {
            Some(end) if boundary && ALLOWED.contains(&name.as_str()) => {
                if closing {
                    out.push_str(&format!("</{name}>"));
                } else if let Some(href) = safe_href(&after[..end]).filter(|_| name == "a") {
                    out.push_str(&format!("<a href=\"{href}\">"));
                } else {
                    out.push_str(&format!("<{name}>"));
                }
                rest = &after[end + 1..];
            }
            _ => out.push_str("&lt;"),
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_formatting_and_neutralises_the_rest() {
        assert_eq!(
            comment_html("<p class=x onclick=y()>Hai <B>a</B></p>"),
            "<p>Hai <b>a</b></p>"
        );
        assert_eq!(
            comment_html("<a href=\"https://x.io\" onmouseover=\"a()\">x</a>"),
            "<a href=\"https://x.io\">x</a>"
        );
        assert_eq!(comment_html("<a href='javascript:alert(1)'>x</a>"), "<a>x</a>");
        assert_eq!(
            comment_html("<script>alert(1)</script>"),
            "&lt;script>alert(1)&lt;/script>"
        );
        assert_eq!(
            comment_html("<img src=x onerror=a()>"),
            "&lt;img src=x onerror=a()>"
        );
        assert_eq!(comment_html("1 < 2 <p"), "1 &lt; 2 &lt;p");
    }
}
