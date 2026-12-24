//! Jinja sederhana (`frappe.render_template`): `{{ ekspresi | filter }}`, `{% if %}`, `{% for %}` (dengan `loop`
//! dan `else`), `{% set %}`, `{% raw %}`, komentar, dan pengendali spasi `-`. Ekspresi memakai
//! [`crate::safe_eval`]. Seperti Frappe, tanpa autoescape; nama yang tidak ada tampil kosong.
//!
//! Belum didukung: `include`, `extends`, `block`, dan `macro`.

use std::cmp::Ordering;

use crate::safe_eval::{Env, Expr, Parser, Val, param, round, to_float, to_int};
use crate::store::Row;
use crate::{Ctx, Error, Result};

const MAX_OUTPUT: usize = 10 * 1024 * 1024;
const MAX_STEPS: usize = 1_000_000;

fn fail(message: impl Into<String>) -> Error {
    Error::validation_kind("TemplateSyntaxError", message.into())
}

#[derive(Debug)]
enum Segment {
    Text(String),
    Output(String),
    Statement(String),
}

#[derive(Debug)]
enum Node {
    Text(String),
    Output(Expr),
    If(Vec<(Expr, Vec<Node>)>, Vec<Node>),
    For {
        vars: Vec<String>,
        iter: Expr,
        filter: Option<Expr>,
        body: Vec<Node>,
        otherwise: Vec<Node>,
    },
    Set(String, Expr),
}

/// Posisi penutup tag `close`, melompati literal teks di dalam tag.
fn closing(source: &str, close: &str, quoted: bool) -> Option<usize> {
    let mut quote = None;
    let mut escaped = false;
    for (i, c) in source.char_indices() {
        match quote {
            Some(q) => {
                if escaped {
                    escaped = false;
                } else if c == '\\' {
                    escaped = true;
                } else if c == q {
                    quote = None;
                }
            }
            None if quoted && (c == '"' || c == '\'') => quote = Some(c),
            None if source[i..].starts_with(close) => return Some(i),
            None => {}
        }
    }
    None
}

fn split(template: &str) -> Result<Vec<Segment>> {
    // Jinja membuang satu baris baru di akhir template.
    let mut rest = template.strip_suffix('\n').unwrap_or(template);
    let mut out = Vec::new();
    let mut trim_next = false;
    let mut raw = false;
    while !rest.is_empty() {
        let found = ["{{", "{%", "{#"]
            .iter()
            .filter_map(|open| rest.find(open).map(|at| (at, *open)))
            .min_by_key(|(at, _)| *at);
        let (at, open) = found.unwrap_or((rest.len(), ""));
        let mut text = &rest[..at];
        if trim_next {
            text = text.trim_start();
            trim_next = false;
        }
        if open.is_empty() {
            out.push(Segment::Text(text.to_string()));
            break;
        }
        let close = match open {
            "{{" => "}}",
            "{%" => "%}",
            _ => "#}",
        };
        let body = &rest[at + 2..];
        let end = closing(body, close, open != "{#").ok_or_else(|| fail(format!("missing '{close}'")))?;
        let mut inner = &body[..end];
        let after = &body[end + 2..];
        if raw {
            let word = inner.trim_matches('-').trim();
            if open == "{%" && word == "endraw" {
                raw = false;
                out.push(Segment::Text(text.to_string()));
            } else {
                // Di dalam `raw`, pembuka tag hanyalah teks.
                out.push(Segment::Text(format!("{text}{open}")));
                rest = body;
                continue;
            }
            rest = after;
            continue;
        }
        if let Some(stripped) = inner.strip_prefix('-') {
            inner = stripped;
            text = text.trim_end();
        }
        if let Some(stripped) = inner.strip_suffix('-') {
            inner = stripped;
            trim_next = true;
        }
        out.push(Segment::Text(text.to_string()));
        let inner = inner.trim().to_string();
        match open {
            "{{" => out.push(Segment::Output(inner)),
            "{%" if inner == "raw" => raw = true,
            "{%" => out.push(Segment::Statement(inner)),
            _ => {}
        }
        rest = after;
    }
    if raw {
        return Err(fail("missing 'endraw'"));
    }
    Ok(out)
}

fn whole(source: &str) -> Result<Expr> {
    let mut parser = Parser::new(source, true)?;
    let expr = parser.expression()?;
    parser.end()?;
    Ok(expr)
}

/// Kata pertama statement dan sisanya.
fn word(statement: &str) -> (&str, &str) {
    let end = statement
        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(statement.len());
    (&statement[..end], statement[end..].trim())
}

/// Simpul satu blok dan statement penutupnya (kata kunci, sisanya).
type Block<'s> = (Vec<Node>, Option<(&'s str, &'s str)>);

/// Simpul sampai statement penutup yang ada di `until`; penutup itu dan sisanya ikut dikembalikan.
fn parse<'s>(segments: &'s [Segment], at: &mut usize, until: &[&str], depth: usize) -> Result<Block<'s>> {
    if depth > 32 {
        return Err(fail("blocks are nested too deeply"));
    }
    let mut nodes = Vec::new();
    while let Some(segment) = segments.get(*at) {
        *at += 1;
        let statement = match segment {
            Segment::Text(text) => {
                if !text.is_empty() {
                    nodes.push(Node::Text(text.clone()));
                }
                continue;
            }
            Segment::Output(source) => {
                nodes.push(Node::Output(whole(source)?));
                continue;
            }
            Segment::Statement(statement) => statement,
        };
        let (keyword, rest) = word(statement);
        if until.contains(&keyword) {
            return Ok((nodes, Some((keyword, rest))));
        }
        match keyword {
            "if" => {
                let mut branches = Vec::new();
                let mut otherwise = Vec::new();
                let mut test = whole(rest)?;
                loop {
                    let (body, end) = parse(segments, at, &["elif", "else", "endif"], depth + 1)?;
                    branches.push((test, body));
                    match end {
                        Some(("elif", rest)) => test = whole(rest)?,
                        Some(("else", _)) => {
                            let (body, end) = parse(segments, at, &["endif"], depth + 1)?;
                            if end.is_none() {
                                return Err(fail("missing 'endif'"));
                            }
                            otherwise = body;
                            break;
                        }
                        Some(_) => break,
                        None => return Err(fail("missing 'endif'")),
                    }
                }
                nodes.push(Node::If(branches, otherwise));
            }
            "for" => {
                let mut parser = Parser::new(rest, true)?;
                let vars = parser.targets()?;
                if !parser.keyword("in") {
                    return Err(fail("expected 'in'"));
                }
                // `or` saja: `if` sesudahnya adalah saringan loop.
                let iter = parser.or()?;
                let filter = if parser.keyword("if") {
                    Some(parser.or()?)
                } else {
                    None
                };
                parser.end()?;
                let (body, end) = parse(segments, at, &["else", "endfor"], depth + 1)?;
                let otherwise = match end {
                    Some(("else", _)) => {
                        let (other, end) = parse(segments, at, &["endfor"], depth + 1)?;
                        if end.is_none() {
                            return Err(fail("missing 'endfor'"));
                        }
                        other
                    }
                    Some(_) => Vec::new(),
                    None => return Err(fail("missing 'endfor'")),
                };
                nodes.push(Node::For {
                    vars,
                    iter,
                    filter,
                    body,
                    otherwise,
                });
            }
            "set" => {
                let mut parser = Parser::new(rest, true)?;
                let name = parser.name()?;
                if !parser.op("=") {
                    return Err(fail("expected '=' in set"));
                }
                let value = parser.expression()?;
                parser.end()?;
                nodes.push(Node::Set(name, value));
            }
            other => return Err(fail(format!("unknown or unsupported tag '{other}'"))),
        }
    }
    Ok((nodes, None))
}

fn compile(template: &str) -> Result<Vec<Node>> {
    let segments = split(template)?;
    let mut at = 0;
    Ok(parse(&segments, &mut at, &[], 0)?.0)
}

struct Output {
    text: String,
    steps: usize,
}

fn run(env: &mut Env<'_, '_>, nodes: &[Node], out: &mut Output) -> Result<()> {
    for node in nodes {
        out.steps += 1;
        if out.steps > MAX_STEPS || out.text.len() > MAX_OUTPUT {
            return Err(fail("template output is too large"));
        }
        match node {
            Node::Text(text) => out.text.push_str(text),
            Node::Output(expr) => {
                let value = env.eval(expr)?;
                out.text.push_str(&value.text());
            }
            Node::If(branches, otherwise) => {
                let mut body = otherwise;
                for (test, branch) in branches {
                    if env.eval(test)?.truthy() {
                        body = branch;
                        break;
                    }
                }
                run(env, body, out)?;
            }
            Node::For {
                vars,
                iter,
                filter,
                body,
                otherwise,
            } => {
                let base = env.vars.len();
                let mut items = Vec::new();
                for item in env.eval(iter)?.items()? {
                    let keep = match filter {
                        Some(filter) => {
                            env.bind(vars, item.clone())?;
                            let keep = env.eval(filter)?.truthy();
                            env.vars.truncate(base);
                            keep
                        }
                        None => true,
                    };
                    if keep {
                        items.push(item);
                    }
                }
                if items.is_empty() {
                    run(env, otherwise, out)?;
                    continue;
                }
                let length = i64::try_from(items.len()).unwrap_or(i64::MAX);
                for (index, item) in (0_i64..).zip(items) {
                    env.vars.push(("loop".into(), loop_value(index, length)));
                    env.bind(vars, item)?;
                    run(env, body, out)?;
                    env.vars.truncate(base);
                }
            }
            Node::Set(name, expr) => {
                let value = env.eval(expr)?;
                env.vars.push((name.clone(), value));
            }
        }
    }
    Ok(())
}

fn loop_value(index: i64, length: i64) -> Val {
    let entry = |k: &str, v: Val| (k.to_string(), v);
    Val::Dict(vec![
        entry("index", Val::Int(index + 1)),
        entry("index0", Val::Int(index)),
        entry("revindex", Val::Int(length - index)),
        entry("first", Val::Bool(index == 0)),
        entry("last", Val::Bool(index + 1 == length)),
        entry("length", Val::Int(length)),
    ])
}

/// `validate_template`: sintaks template, tanpa dijalankan.
pub fn validate(template: &str) -> Result<()> {
    compile(template).map(|_| ())
}

/// `frappe.render_template(template, context)`. Dokumen di `context` sebaiknya lewat
/// [`crate::safe_eval::doc_value`].
pub fn render(ctx: &mut Ctx<'_>, template: &str, context: &Row) -> Result<String> {
    let nodes = compile(template)?;
    let vars = context
        .iter()
        .map(|(k, v)| (k.clone(), Val::from_json(v)))
        .collect();
    let mut env = Env {
        ctx,
        vars,
        lenient: true,
    };
    let mut out = Output {
        text: String::new(),
        steps: 0,
    };
    run(&mut env, &nodes, &mut out)?;
    Ok(out.text)
}

/// Atribut `a.b.c` sebuah elemen untuk argumen `attribute=`.
fn attribute(item: &Val, path: &str) -> Val {
    path.split('.')
        .try_fold(item, |value, key| value.get(key))
        .cloned()
        .unwrap_or(Val::Undefined)
}

fn sort_order(a: &Val, b: &Val) -> Ordering {
    match (a, b) {
        (Val::Str(a), Val::Str(b)) => a.to_lowercase().cmp(&b.to_lowercase()),
        _ => to_float(a).partial_cmp(&to_float(b)).unwrap_or(Ordering::Equal),
    }
}

fn title(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut start = true;
    for c in text.chars() {
        if start {
            out.extend(c.to_uppercase());
        } else {
            out.extend(c.to_lowercase());
        }
        start = c.is_whitespace() || "-([{<".contains(c);
    }
    out
}

/// Filter Jinja bawaan.
pub(crate) fn filter(name: &str, value: Val, args: &[Val], kwargs: &[(String, Val)]) -> Result<Val> {
    let arg = |i: usize, key: &str| param(args, kwargs, i, key);
    Ok(match name {
        "upper" => Val::Str(value.text().to_uppercase()),
        "lower" => Val::Str(value.text().to_lowercase()),
        "title" => Val::Str(title(&value.text())),
        "capitalize" => {
            let text = value.text().to_lowercase();
            let mut chars = text.chars();
            Val::Str(match chars.next() {
                Some(c) => c.to_uppercase().chain(chars).collect(),
                None => String::new(),
            })
        }
        "trim" => Val::Str(value.text().trim().to_string()),
        "string" => Val::Str(value.text()),
        "safe" => value,
        "e" | "escape" => Val::Str(
            value
                .text()
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('"', "&#34;")
                .replace('\'', "&#39;"),
        ),
        "length" | "count" => Val::Int(i64::try_from(value.items()?.len()).unwrap_or(i64::MAX)),
        "default" | "d" => {
            let boolean = arg(1, "boolean").is_some_and(|v| v.truthy());
            if value == Val::Undefined || boolean && !value.truthy() {
                arg(0, "default_value").unwrap_or_else(|| Val::Str(String::new()))
            } else {
                value
            }
        }
        "int" => Val::Int(to_int(&value)),
        "float" => Val::Float(to_float(&value)),
        "round" => Val::Float(round(
            to_float(&value),
            arg(0, "precision").map_or(0, |p| to_int(&p)),
        )),
        "abs" => match value {
            Val::Int(n) => Val::Int(n.saturating_abs()),
            other => Val::Float(to_float(&other).abs()),
        },
        "replace" => {
            let from = arg(0, "old").unwrap_or(Val::Undefined).text();
            let to = arg(1, "new").unwrap_or(Val::Undefined).text();
            let text = value.text();
            if !from.is_empty() && to.len().saturating_mul(text.len()) > MAX_OUTPUT {
                return Err(fail("string is too large"));
            }
            Val::Str(text.replace(&from, &to))
        }
        "list" => Val::List(value.items()?),
        "first" => value.items()?.into_iter().next().unwrap_or(Val::Undefined),
        "last" => value.items()?.pop().unwrap_or(Val::Undefined),
        "join" => {
            let separator = arg(0, "d").map(|v| v.text()).unwrap_or_default();
            let path = arg(1, "attribute").map(|v| v.text());
            let parts: Vec<String> = value
                .items()?
                .iter()
                .map(|item| match &path {
                    Some(path) => attribute(item, path).text(),
                    None => item.text(),
                })
                .collect();
            Val::Str(parts.join(&separator))
        }
        "map" => {
            let Some(path) = kwargs.iter().find(|(k, _)| k == "attribute") else {
                return Err(fail("map filter needs 'attribute'"));
            };
            let path = path.1.text();
            Val::List(value.items()?.iter().map(|item| attribute(item, &path)).collect())
        }
        "sum" => {
            let path = arg(0, "attribute").map(|v| v.text());
            let start = arg(1, "start").unwrap_or(Val::Int(0));
            let items: Vec<Val> = value
                .items()?
                .into_iter()
                .map(|item| match &path {
                    Some(path) => attribute(&item, path),
                    None => item,
                })
                .collect();
            let whole = items
                .iter()
                .chain(std::iter::once(&start))
                .all(|v| matches!(v, Val::Int(_)));
            if whole {
                Val::Int(items.iter().map(to_int).fold(to_int(&start), i64::saturating_add))
            } else {
                Val::Float(items.iter().map(to_float).sum::<f64>() + to_float(&start))
            }
        }
        "sort" => {
            let reverse = arg(0, "reverse").is_some_and(|v| v.truthy());
            let path = kwargs
                .iter()
                .find(|(k, _)| k == "attribute")
                .map(|(_, v)| v.text());
            let mut items = value.items()?;
            items.sort_by(|a, b| match &path {
                Some(path) => sort_order(&attribute(a, path), &attribute(b, path)),
                None => sort_order(a, b),
            });
            if reverse {
                items.reverse();
            }
            Val::List(items)
        }
        other => return Err(fail(format!("No filter named '{other}'"))),
    })
}
