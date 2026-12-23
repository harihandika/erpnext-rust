//! Ekspresi gaya Python untuk syarat yang ditulis pengguna (`frappe.safe_eval`): kondisi SLA, Pricing Rule, dan
//! sejenisnya. Mesin yang sama mengevaluasi ekspresi di template ([`crate::template`]).
//!
//! Yang didukung: literal, nama, atribut dan indeks, operator `and or not`, perbandingan berantai, `in`, `is`,
//! aritmetika Python, `a if c else b`, comprehension, method teks/dict yang umum, fungsi bawaan (`len`, `flt`,
//! `cint`, `any`, ...), `frappe.utils.*` tanggal dan angka, serta `frappe.db.get_value`/`exists`. Tidak ada
//! `lambda`, penugasan, atau `import`.

use std::cmp::Ordering;

use frappe_meta::FieldType;
use frappe_meta::chrono::NaiveDate;
use frappe_meta::serde_json::{self, Map, Value};

use crate::store::Row;
use crate::{Ctx, Error, Result, dates, num};

const MAX_DEPTH: usize = 64;
const MAX_ITEMS: usize = 100_000;
const MAX_TEXT: usize = 10 * 1024 * 1024;

fn fail(message: impl Into<String>) -> Error {
    Error::validation_kind("SyntaxError", message.into())
}

/// Nilai saat evaluasi. `Undefined` hanya muncul di template (nama yang tidak ada).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Val {
    Undefined,
    None,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    List(Vec<Val>),
    Dict(Vec<(String, Val)>),
    Module(String),
}

impl Val {
    pub(crate) fn from_json(value: &Value) -> Val {
        match value {
            Value::Null => Val::None,
            Value::Bool(b) => Val::Bool(*b),
            Value::Number(n) => n
                .as_i64()
                .map(Val::Int)
                .or_else(|| n.as_f64().map(Val::Float))
                .unwrap_or(Val::None),
            Value::String(s) => Val::Str(s.clone()),
            Value::Array(items) => Val::List(items.iter().map(Val::from_json).collect()),
            Value::Object(map) => Val::from_row(map),
        }
    }

    pub(crate) fn from_row(row: &Row) -> Val {
        Val::Dict(row.iter().map(|(k, v)| (k.clone(), Val::from_json(v))).collect())
    }

    fn to_json(&self) -> Value {
        match self {
            Val::Undefined | Val::None | Val::Module(_) => Value::Null,
            Val::Bool(b) => Value::Bool(*b),
            Val::Int(i) => Value::from(*i),
            Val::Float(f) => Value::from(*f),
            Val::Str(s) => Value::from(s.as_str()),
            Val::List(items) => Value::Array(items.iter().map(Val::to_json).collect()),
            Val::Dict(items) => Value::Object(
                items
                    .iter()
                    .map(|(k, v)| (k.clone(), v.to_json()))
                    .collect::<Map<_, _>>(),
            ),
        }
    }

    pub(crate) fn truthy(&self) -> bool {
        match self {
            Val::Undefined | Val::None => false,
            Val::Bool(b) => *b,
            Val::Int(i) => *i != 0,
            Val::Float(f) => *f != 0.0,
            Val::Str(s) => !s.is_empty(),
            Val::List(items) => !items.is_empty(),
            Val::Dict(items) => !items.is_empty(),
            Val::Module(_) => true,
        }
    }

    fn type_name(&self) -> &'static str {
        match self {
            Val::Undefined => "Undefined",
            Val::None => "NoneType",
            Val::Bool(_) => "bool",
            Val::Int(_) => "int",
            Val::Float(_) => "float",
            Val::Str(_) => "str",
            Val::List(_) => "list",
            Val::Dict(_) => "dict",
            Val::Module(_) => "module",
        }
    }

    /// `str(value)` Python; `Undefined` menjadi teks kosong.
    pub(crate) fn text(&self) -> String {
        match self {
            Val::Undefined => String::new(),
            Val::Str(s) => s.clone(),
            other => other.repr(),
        }
    }

    fn repr(&self) -> String {
        match self {
            Val::Undefined => String::new(),
            Val::None => "None".into(),
            Val::Bool(true) => "True".into(),
            Val::Bool(false) => "False".into(),
            Val::Int(i) => i.to_string(),
            Val::Float(f) => py_float(*f),
            Val::Str(s) => format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'")),
            Val::List(items) => {
                let items: Vec<String> = items.iter().map(Val::repr).collect();
                format!("[{}]", items.join(", "))
            }
            Val::Dict(items) => {
                let items: Vec<String> = items
                    .iter()
                    .map(|(k, v)| format!("{}: {}", Val::Str(k.clone()).repr(), v.repr()))
                    .collect();
                format!("{{{}}}", items.join(", "))
            }
            Val::Module(path) => format!("<module '{path}'>"),
        }
    }

    /// Angka (bool ikut sebagai 0/1).
    fn number(&self) -> Option<Num> {
        match self {
            Val::Bool(b) => Some(Num::Int(i64::from(*b))),
            Val::Int(i) => Some(Num::Int(*i)),
            Val::Float(f) => Some(Num::Float(*f)),
            _ => None,
        }
    }

    /// Elemen bila nilai ini bisa diiterasi.
    pub(crate) fn items(&self) -> Result<Vec<Val>> {
        match self {
            Val::Undefined => Ok(Vec::new()),
            Val::List(items) => Ok(items.clone()),
            Val::Dict(items) => Ok(items.iter().map(|(k, _)| Val::Str(k.clone())).collect()),
            Val::Str(s) => Ok(s.chars().map(|c| Val::Str(c.to_string())).collect()),
            other => Err(fail(format!("'{}' object is not iterable", other.type_name()))),
        }
    }

    pub(crate) fn get(&self, key: &str) -> Option<&Val> {
        match self {
            Val::Dict(items) => items.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Num {
    Int(i64),
    Float(f64),
}

impl Num {
    fn float(self) -> f64 {
        match self {
            Num::Int(i) => i as f64,
            Num::Float(f) => f,
        }
    }
}

fn py_float(f: f64) -> String {
    if f.is_nan() {
        return "nan".into();
    }
    if f.is_infinite() {
        return if f > 0.0 { "inf".into() } else { "-inf".into() };
    }
    let out = format!("{f:?}");
    match out.split_once('e') {
        Some((mantissa, exp)) if !exp.starts_with('-') => format!("{mantissa}e+{exp}"),
        _ => out,
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Int(i64),
    Float(f64),
    Str(String),
    Name(String),
    Op(&'static str),
    End,
}

const OPERATORS: [&str; 27] = [
    "==", "!=", "<=", ">=", "//", "**", "+", "-", "*", "/", "%", "(", ")", "[", "]", "{", "}", ",", ":", ".",
    "<", ">", "=", "|", "~", "&", "^",
];

fn lex(source: &str) -> Result<Vec<Tok>> {
    let chars: Vec<char> = source.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied().unwrap_or(' ');
        if c.is_whitespace() || c == '\\' && next.is_whitespace() {
            i += 1;
        } else if c.is_ascii_digit() || c == '.' && next.is_ascii_digit() {
            let start = i;
            let mut float = false;
            while i < chars.len() {
                let d = chars[i];
                let exp_sign = (d == '+' || d == '-') && matches!(chars[i - 1], 'e' | 'E');
                if d == '.' || d == 'e' || d == 'E' {
                    float = true;
                } else if !(d.is_ascii_digit() || d == '_' || exp_sign) {
                    break;
                }
                i += 1;
            }
            let text: String = chars[start..i].iter().filter(|c| **c != '_').collect();
            let int = if float { None } else { text.parse().ok() };
            out.push(match int {
                Some(n) => Tok::Int(n),
                None => Tok::Float(text.parse().map_err(|_| fail(format!("invalid number {text}")))?),
            });
        } else if c == '"' || c == '\'' {
            let mut text = String::new();
            i += 1;
            loop {
                let Some(&d) = chars.get(i) else {
                    return Err(fail("unterminated string literal"));
                };
                i += 1;
                if d == c {
                    break;
                }
                if d != '\\' {
                    text.push(d);
                    continue;
                }
                let Some(&e) = chars.get(i) else {
                    return Err(fail("unterminated string literal"));
                };
                i += 1;
                match e {
                    'n' => text.push('\n'),
                    't' => text.push('\t'),
                    'r' => text.push('\r'),
                    '\\' | '\'' | '"' => text.push(e),
                    other => {
                        text.push('\\');
                        text.push(other);
                    }
                }
            }
            out.push(Tok::Str(text));
        } else if c.is_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            out.push(Tok::Name(chars[start..i].iter().collect()));
        } else {
            let two: String = [c, next].iter().collect();
            let op = OPERATORS
                .iter()
                .copied()
                .find(|op| op.len() == 2 && *op == two)
                .or_else(|| {
                    OPERATORS
                        .iter()
                        .copied()
                        .find(|op| op.len() == 1 && op.starts_with(c))
                })
                .ok_or_else(|| fail(format!("invalid character '{c}'")))?;
            i += op.len();
            out.push(Tok::Op(op));
        }
    }
    out.push(Tok::End);
    Ok(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cmp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    In,
    NotIn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Bin {
    Add,
    Sub,
    Mul,
    Div,
    FloorDiv,
    Mod,
    Pow,
    Concat,
}

/// Pohon ekspresi.
#[derive(Debug, Clone)]
pub(crate) enum Expr {
    Lit(Val),
    Name(String),
    List(Vec<Expr>),
    Dict(Vec<(Expr, Expr)>),
    Attr(Box<Expr>, String),
    Index(Box<Expr>, Box<Expr>),
    Call(Box<Expr>, Vec<Expr>, Vec<(String, Expr)>),
    Not(Box<Expr>),
    Neg(Box<Expr>),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Compare(Box<Expr>, Vec<(Cmp, Expr)>),
    Binary(Box<Expr>, Bin, Box<Expr>),
    Cond(Box<Expr>, Box<Expr>, Option<Box<Expr>>),
    Comp {
        element: Box<Expr>,
        vars: Vec<String>,
        iter: Box<Expr>,
        filter: Option<Box<Expr>>,
    },
    /// `x is [not] <nama>`.
    Test(Box<Expr>, String, bool),
    /// Filter Jinja `x | nama(args)`.
    Filter(Box<Expr>, String, Vec<Expr>, Vec<(String, Expr)>),
}

/// Penguraian satu ekspresi; `template` menambah filter `|` dan penggabungan `~` Jinja.
pub(crate) struct Parser {
    tokens: Vec<Tok>,
    at: usize,
    depth: usize,
    template: bool,
}

type Args = (Vec<Expr>, Vec<(String, Expr)>);

impl Parser {
    pub(crate) fn new(source: &str, template: bool) -> Result<Parser> {
        Ok(Parser {
            tokens: lex(source)?,
            at: 0,
            depth: 0,
            template,
        })
    }

    fn peek(&self) -> &Tok {
        self.tokens.get(self.at).unwrap_or(&Tok::End)
    }

    fn peek_at(&self, ahead: usize) -> &Tok {
        self.tokens.get(self.at + ahead).unwrap_or(&Tok::End)
    }

    fn advance(&mut self) -> Tok {
        let tok = self.peek().clone();
        self.at += 1;
        tok
    }

    pub(crate) fn op(&mut self, op: &str) -> bool {
        let found = matches!(self.peek(), Tok::Op(o) if *o == op);
        if found {
            self.at += 1;
        }
        found
    }

    pub(crate) fn keyword(&mut self, word: &str) -> bool {
        let found = matches!(self.peek(), Tok::Name(n) if n == word);
        if found {
            self.at += 1;
        }
        found
    }

    fn expect(&mut self, op: &str) -> Result<()> {
        if self.op(op) {
            Ok(())
        } else {
            Err(fail(format!("expected '{op}'")))
        }
    }

    pub(crate) fn name(&mut self) -> Result<String> {
        match self.advance() {
            Tok::Name(n) => Ok(n),
            _ => Err(fail("expected a name")),
        }
    }

    pub(crate) fn end(&self) -> Result<()> {
        match self.peek() {
            Tok::End => Ok(()),
            _ => Err(fail("invalid syntax")),
        }
    }

    pub(crate) fn expression(&mut self) -> Result<Expr> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(fail("expression is nested too deeply"));
        }
        let mut out = self.or()?;
        if self.keyword("if") {
            let test = self.or()?;
            let other = if self.keyword("else") {
                Some(Box::new(self.expression()?))
            } else if self.template {
                None
            } else {
                return Err(fail("expected 'else' after 'if' expression"));
            };
            out = Expr::Cond(Box::new(out), Box::new(test), other);
        }
        self.depth -= 1;
        Ok(out)
    }

    pub(crate) fn or(&mut self) -> Result<Expr> {
        let mut out = self.and()?;
        while self.keyword("or") {
            out = Expr::Or(Box::new(out), Box::new(self.and()?));
        }
        Ok(out)
    }

    fn and(&mut self) -> Result<Expr> {
        let mut out = self.not()?;
        while self.keyword("and") {
            out = Expr::And(Box::new(out), Box::new(self.not()?));
        }
        Ok(out)
    }

    fn not(&mut self) -> Result<Expr> {
        if self.keyword("not") {
            self.depth += 1;
            if self.depth > MAX_DEPTH {
                return Err(fail("expression is nested too deeply"));
            }
            let inner = self.not()?;
            self.depth -= 1;
            return Ok(Expr::Not(Box::new(inner)));
        }
        self.comparison()
    }

    fn comparison(&mut self) -> Result<Expr> {
        let first = self.concat()?;
        let mut rest = Vec::new();
        loop {
            let cmp = if self.op("==") {
                Cmp::Eq
            } else if self.op("!=") {
                Cmp::Ne
            } else if self.op("<=") {
                Cmp::Le
            } else if self.op(">=") {
                Cmp::Ge
            } else if self.op("<") {
                Cmp::Lt
            } else if self.op(">") {
                Cmp::Gt
            } else if self.keyword("in") {
                Cmp::In
            } else if matches!(self.peek(), Tok::Name(n) if n == "not")
                && matches!(self.peek_at(1), Tok::Name(n) if n == "in")
            {
                self.at += 2;
                Cmp::NotIn
            } else if rest.is_empty() && self.keyword("is") {
                let negated = self.keyword("not");
                let test = self.name()?;
                return Ok(Expr::Test(Box::new(first), test, negated));
            } else {
                break;
            };
            rest.push((cmp, self.concat()?));
        }
        Ok(if rest.is_empty() {
            first
        } else {
            Expr::Compare(Box::new(first), rest)
        })
    }

    fn concat(&mut self) -> Result<Expr> {
        let mut out = self.arithmetic()?;
        while self.template && self.op("~") {
            out = Expr::Binary(Box::new(out), Bin::Concat, Box::new(self.arithmetic()?));
        }
        Ok(out)
    }

    fn arithmetic(&mut self) -> Result<Expr> {
        let mut out = self.term()?;
        loop {
            let op = if self.op("+") {
                Bin::Add
            } else if self.op("-") {
                Bin::Sub
            } else {
                return Ok(out);
            };
            out = Expr::Binary(Box::new(out), op, Box::new(self.term()?));
        }
    }

    fn term(&mut self) -> Result<Expr> {
        let mut out = self.filtered()?;
        loop {
            let op = if self.op("*") {
                Bin::Mul
            } else if self.op("//") {
                Bin::FloorDiv
            } else if self.op("/") {
                Bin::Div
            } else if self.op("%") {
                Bin::Mod
            } else {
                return Ok(out);
            };
            out = Expr::Binary(Box::new(out), op, Box::new(self.filtered()?));
        }
    }

    fn filtered(&mut self) -> Result<Expr> {
        let mut out = self.unary()?;
        while self.template && self.op("|") {
            let name = self.name()?;
            let (args, kwargs) = if self.op("(") {
                self.arguments()?
            } else {
                (Vec::new(), Vec::new())
            };
            out = Expr::Filter(Box::new(out), name, args, kwargs);
        }
        Ok(out)
    }

    fn unary(&mut self) -> Result<Expr> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(fail("expression is nested too deeply"));
        }
        let out = if self.op("-") {
            Expr::Neg(Box::new(self.unary()?))
        } else if self.op("+") {
            self.unary()?
        } else {
            self.power()?
        };
        self.depth -= 1;
        Ok(out)
    }

    fn power(&mut self) -> Result<Expr> {
        let base = self.postfix()?;
        Ok(if self.op("**") {
            Expr::Binary(Box::new(base), Bin::Pow, Box::new(self.unary()?))
        } else {
            base
        })
    }

    fn postfix(&mut self) -> Result<Expr> {
        let mut out = self.primary()?;
        loop {
            if self.op(".") {
                out = Expr::Attr(Box::new(out), self.name()?);
            } else if self.op("(") {
                let (args, kwargs) = self.arguments()?;
                out = Expr::Call(Box::new(out), args, kwargs);
            } else if self.op("[") {
                let index = self.expression()?;
                self.expect("]")?;
                out = Expr::Index(Box::new(out), Box::new(index));
            } else {
                return Ok(out);
            }
        }
    }

    /// Argumen panggilan sesudah `(`, termasuk `)`.
    fn arguments(&mut self) -> Result<Args> {
        let mut args = Vec::new();
        let mut kwargs = Vec::new();
        while !self.op(")") {
            let keyword = matches!(self.peek(), Tok::Name(_)) && matches!(self.peek_at(1), Tok::Op("="));
            if keyword {
                let name = self.name()?;
                self.expect("=")?;
                kwargs.push((name, self.expression()?));
            } else {
                let value = self.expression()?;
                args.push(self.comprehension(value)?);
            }
            if !self.op(",") {
                self.expect(")")?;
                break;
            }
        }
        Ok((args, kwargs))
    }

    /// `element for x in iter [if syarat]` bila diikuti `for`; selain itu `element` apa adanya.
    fn comprehension(&mut self, element: Expr) -> Result<Expr> {
        if !self.keyword("for") {
            return Ok(element);
        }
        let vars = self.targets()?;
        if !self.keyword("in") {
            return Err(fail("expected 'in'"));
        }
        let iter = self.or()?;
        let filter = if self.keyword("if") {
            Some(Box::new(self.or()?))
        } else {
            None
        };
        Ok(Expr::Comp {
            element: Box::new(element),
            vars,
            iter: Box::new(iter),
            filter,
        })
    }

    /// Nama variabel loop: `x` atau `k, v`.
    pub(crate) fn targets(&mut self) -> Result<Vec<String>> {
        let paren = self.op("(");
        let mut vars = vec![self.name()?];
        while self.op(",") {
            vars.push(self.name()?);
        }
        if paren {
            self.expect(")")?;
        }
        Ok(vars)
    }

    fn primary(&mut self) -> Result<Expr> {
        Ok(match self.advance() {
            Tok::Int(n) => Expr::Lit(Val::Int(n)),
            Tok::Float(f) => Expr::Lit(Val::Float(f)),
            Tok::Str(mut s) => {
                while let Tok::Str(more) = self.peek() {
                    s.push_str(more);
                    self.at += 1;
                }
                Expr::Lit(Val::Str(s))
            }
            Tok::Name(n) => match n.as_str() {
                "True" | "true" => Expr::Lit(Val::Bool(true)),
                "False" | "false" => Expr::Lit(Val::Bool(false)),
                "None" | "none" => Expr::Lit(Val::None),
                "lambda" | "import" | "and" | "or" | "if" | "else" | "for" | "in" | "is" => {
                    return Err(fail(format!("invalid syntax near '{n}'")));
                }
                _ => Expr::Name(n),
            },
            Tok::Op("(") => {
                if self.op(")") {
                    return Ok(Expr::List(Vec::new()));
                }
                let first = self.expression()?;
                let first = self.comprehension(first)?;
                if self.op(")") {
                    return Ok(first);
                }
                self.expect(",")?;
                let mut items = vec![first];
                while !self.op(")") {
                    items.push(self.expression()?);
                    if !self.op(",") {
                        self.expect(")")?;
                        break;
                    }
                }
                Expr::List(items)
            }
            Tok::Op("[") => {
                let mut items = Vec::new();
                while !self.op("]") {
                    let value = self.expression()?;
                    let value = self.comprehension(value)?;
                    if items.is_empty() && matches!(value, Expr::Comp { .. }) {
                        self.expect("]")?;
                        return Ok(value);
                    }
                    items.push(value);
                    if !self.op(",") {
                        self.expect("]")?;
                        break;
                    }
                }
                Expr::List(items)
            }
            Tok::Op("{") => {
                let mut items = Vec::new();
                while !self.op("}") {
                    let key = self.expression()?;
                    self.expect(":")?;
                    items.push((key, self.expression()?));
                    if !self.op(",") {
                        self.expect("}")?;
                        break;
                    }
                }
                Expr::Dict(items)
            }
            _ => return Err(fail("invalid syntax")),
        })
    }
}

/// Lingkungan evaluasi: variabel (yang terakhir menang) dan konteks dokumen untuk `frappe.db` dan tanggal.
pub(crate) struct Env<'e, 'a> {
    pub(crate) ctx: &'e mut Ctx<'a>,
    pub(crate) vars: Vec<(String, Val)>,
    /// Template: nama yang tidak ada menjadi `Undefined`, bukan error.
    pub(crate) lenient: bool,
}

fn equal(a: &Val, b: &Val) -> bool {
    match (a.number(), b.number()) {
        (Some(Num::Int(x)), Some(Num::Int(y))) => x == y,
        (Some(x), Some(y)) => x.float() == y.float(),
        _ => match (a, b) {
            (Val::List(x), Val::List(y)) => x.len() == y.len() && x.iter().zip(y).all(|(x, y)| equal(x, y)),
            _ => a == b,
        },
    }
}

fn order(a: &Val, b: &Val) -> Result<Ordering> {
    let unsupported = || {
        fail(format!(
            "comparison not supported between instances of '{}' and '{}'",
            a.type_name(),
            b.type_name()
        ))
    };
    match (a.number(), b.number()) {
        (Some(Num::Int(x)), Some(Num::Int(y))) => Ok(x.cmp(&y)),
        (Some(x), Some(y)) => x.float().partial_cmp(&y.float()).ok_or_else(unsupported),
        _ => match (a, b) {
            (Val::Str(x), Val::Str(y)) => Ok(x.cmp(y)),
            _ => Err(unsupported()),
        },
    }
}

fn contains(container: &Val, item: &Val) -> Result<bool> {
    Ok(match container {
        Val::Undefined => false,
        Val::Str(s) => match item {
            Val::Str(part) => s.contains(part.as_str()),
            other => {
                return Err(fail(format!(
                    "'in <string>' requires string as left operand, not {}",
                    other.type_name()
                )));
            }
        },
        Val::List(items) => items.iter().any(|v| equal(v, item)),
        Val::Dict(items) => items.iter().any(|(k, _)| matches!(item, Val::Str(s) if s == k)),
        other => {
            return Err(fail(format!(
                "argument of type '{}' is not iterable",
                other.type_name()
            )));
        }
    })
}

fn arithmetic(op: Bin, a: &Val, b: &Val) -> Result<Val> {
    if op == Bin::Concat {
        return Ok(Val::Str(limited(a.text() + &b.text())?));
    }
    match (op, a, b) {
        (Bin::Add, Val::Str(x), Val::Str(y)) => return Ok(Val::Str(limited(format!("{x}{y}"))?)),
        (Bin::Add, Val::List(x), Val::List(y)) => {
            let mut out = x.clone();
            out.extend(y.iter().cloned());
            if out.len() > MAX_ITEMS {
                return Err(fail("list is too large"));
            }
            return Ok(Val::List(out));
        }
        (Bin::Mul, Val::Str(s), Val::Int(n)) | (Bin::Mul, Val::Int(n), Val::Str(s)) => {
            let n = usize::try_from(*n).unwrap_or(0);
            if s.len().saturating_mul(n) > MAX_TEXT {
                return Err(fail("string is too large"));
            }
            return Ok(Val::Str(s.repeat(n)));
        }
        _ => {}
    }
    let (Some(x), Some(y)) = (a.number(), b.number()) else {
        return Err(fail(format!(
            "unsupported operand type(s): '{}' and '{}'",
            a.type_name(),
            b.type_name()
        )));
    };
    let zero = || Error::validation_kind("ZeroDivisionError", "division by zero".to_string());
    if let (Num::Int(x), Num::Int(y)) = (x, y) {
        let exact = match op {
            Bin::Add => x.checked_add(y),
            Bin::Sub => x.checked_sub(y),
            Bin::Mul => x.checked_mul(y),
            Bin::FloorDiv | Bin::Mod => {
                if y == 0 {
                    return Err(zero());
                }
                // Pembagian lantai Python: sisa bertanda sama dengan pembagi.
                match (x.checked_div(y), x.checked_rem(y)) {
                    (Some(q), Some(r)) => {
                        let adjust = r != 0 && (r < 0) != (y < 0);
                        Some(if op == Bin::Mod {
                            if adjust { r + y } else { r }
                        } else if adjust {
                            q - 1
                        } else {
                            q
                        })
                    }
                    _ => None,
                }
            }
            Bin::Pow => u32::try_from(y).ok().and_then(|y| x.checked_pow(y)),
            Bin::Div | Bin::Concat => None,
        };
        if let Some(n) = exact {
            return Ok(Val::Int(n));
        }
    }
    let (x, y) = (x.float(), y.float());
    if y == 0.0 && matches!(op, Bin::Div | Bin::FloorDiv | Bin::Mod) {
        return Err(zero());
    }
    Ok(Val::Float(match op {
        Bin::Add => x + y,
        Bin::Sub => x - y,
        Bin::Mul => x * y,
        Bin::Div => x / y,
        Bin::FloorDiv => (x / y).floor(),
        Bin::Mod => x - (x / y).floor() * y,
        Bin::Pow => x.powf(y),
        Bin::Concat => return Err(fail("invalid operator")),
    }))
}

fn limited(text: String) -> Result<String> {
    if text.len() > MAX_TEXT {
        return Err(fail("string is too large"));
    }
    Ok(text)
}

fn arg(args: &[Val], i: usize) -> Val {
    args.get(i).cloned().unwrap_or(Val::None)
}

/// Argumen ke-`i` atau keyword `name`.
pub(crate) fn param(args: &[Val], kwargs: &[(String, Val)], i: usize, name: &str) -> Option<Val> {
    args.get(i)
        .cloned()
        .or_else(|| kwargs.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone()))
}

pub(crate) fn to_int(value: &Val) -> i64 {
    num::cint(&value.to_json(), 0)
}

pub(crate) fn to_float(value: &Val) -> f64 {
    match value.number() {
        Some(n) => n.float(),
        None => num::flt(&value.to_json()).to_string().parse().unwrap_or(0.0),
    }
}

/// `round(value, precision)` Python (setengah ke genap atas nilai biner).
pub(crate) fn round(value: f64, precision: i64) -> f64 {
    let precision = usize::try_from(precision.clamp(0, 17)).unwrap_or(0);
    format!("{value:.precision$}").parse().unwrap_or(value)
}

fn iso(date: NaiveDate) -> Val {
    Val::Str(date.format("%Y-%m-%d").to_string())
}

/// Method bawaan teks, dict, dan list; `None` bila tidak dikenal.
fn value_method(object: &Val, name: &str, args: &[Val]) -> Option<Result<Val>> {
    let text = |i: usize| arg(args, i).text();
    Some(Ok(match (object, name) {
        (Val::Dict(_), "get") => object.get(&text(0)).cloned().unwrap_or_else(|| arg(args, 1)),
        (Val::Dict(items), "keys") => Val::List(items.iter().map(|(k, _)| Val::Str(k.clone())).collect()),
        (Val::Dict(items), "values") => Val::List(items.iter().map(|(_, v)| v.clone()).collect()),
        (Val::Dict(items), "items") => Val::List(
            items
                .iter()
                .map(|(k, v)| Val::List(vec![Val::Str(k.clone()), v.clone()]))
                .collect(),
        ),
        (Val::Str(s), "lower") => Val::Str(s.to_lowercase()),
        (Val::Str(s), "upper") => Val::Str(s.to_uppercase()),
        (Val::Str(s), "strip") => Val::Str(s.trim().to_string()),
        (Val::Str(s), "startswith") => Val::Bool(s.starts_with(&text(0))),
        (Val::Str(s), "endswith") => Val::Bool(s.ends_with(&text(0))),
        (Val::Str(s), "split") => Val::List(match args.first() {
            None | Some(Val::None) => s.split_whitespace().map(|p| Val::Str(p.into())).collect(),
            Some(sep) => {
                let sep = sep.text();
                if sep.is_empty() {
                    return Some(Err(fail("empty separator")));
                }
                s.split(&sep).map(|p| Val::Str(p.into())).collect()
            }
        }),
        (Val::Str(s), "replace") => {
            let (from, to) = (text(0), text(1));
            if !from.is_empty() && to.len().saturating_mul(s.len()) > MAX_TEXT {
                return Some(Err(fail("string is too large")));
            }
            Val::Str(s.replace(&from, &to))
        }
        (Val::Str(s), "join") => match arg(args, 0).items() {
            Ok(items) => Val::Str(items.iter().map(Val::text).collect::<Vec<_>>().join(s.as_str())),
            Err(e) => return Some(Err(e)),
        },
        (Val::List(items), "count") => {
            let n = items.iter().filter(|v| equal(v, &arg(args, 0))).count();
            Val::Int(i64::try_from(n).unwrap_or(i64::MAX))
        }
        _ => return None,
    }))
}

impl Env<'_, '_> {
    fn lookup(&self, name: &str) -> Option<Val> {
        self.vars
            .iter()
            .rev()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.clone())
    }

    fn all(&mut self, items: &[Expr]) -> Result<Vec<Val>> {
        items.iter().map(|e| self.eval(e)).collect()
    }

    fn named(&mut self, items: &[(String, Expr)]) -> Result<Vec<(String, Val)>> {
        items
            .iter()
            .map(|(k, e)| Ok::<_, Error>((k.clone(), self.eval(e)?)))
            .collect()
    }

    /// Mengikat variabel loop ke `item`.
    pub(crate) fn bind(&mut self, vars: &[String], item: Val) -> Result<()> {
        if let [var] = vars {
            self.vars.push((var.clone(), item));
            return Ok(());
        }
        let parts = item.items()?;
        if parts.len() != vars.len() {
            return Err(fail("cannot unpack loop value"));
        }
        self.vars.extend(vars.iter().cloned().zip(parts));
        Ok(())
    }

    fn attribute(&mut self, object: Val, name: &str) -> Result<Val> {
        if name.starts_with('_') {
            return Err(fail(format!("access to '{name}' is not allowed")));
        }
        Ok(match object {
            Val::Module(path) => Val::Module(format!("{path}.{name}")),
            Val::Dict(_) => object.get(name).cloned().unwrap_or(Val::None),
            _ if self.lenient => Val::Undefined,
            other => {
                return Err(fail(format!(
                    "'{}' object has no attribute '{name}'",
                    other.type_name()
                )));
            }
        })
    }

    pub(crate) fn eval(&mut self, expr: &Expr) -> Result<Val> {
        Ok(match expr {
            Expr::Lit(v) => v.clone(),
            Expr::Name(name) => match self.lookup(name) {
                Some(v) => v,
                None if name == "frappe" => Val::Module(name.clone()),
                None if self.lenient => Val::Undefined,
                None => {
                    return Err(Error::validation_kind(
                        "NameError",
                        format!("name '{name}' is not defined"),
                    ));
                }
            },
            Expr::List(items) => Val::List(self.all(items)?),
            Expr::Dict(items) => {
                let mut out: Vec<(String, Val)> = Vec::with_capacity(items.len());
                for (k, v) in items {
                    let key = self.eval(k)?.text();
                    let value = self.eval(v)?;
                    out.retain(|(k, _)| *k != key);
                    out.push((key, value));
                }
                Val::Dict(out)
            }
            Expr::Attr(object, name) => {
                let object = self.eval(object)?;
                self.attribute(object, name)?
            }
            Expr::Index(object, index) => {
                let object = self.eval(object)?;
                let index = self.eval(index)?;
                self.index(&object, &index)?
            }
            Expr::Call(function, args, kwargs) => {
                let args = self.all(args)?;
                let kwargs = self.named(kwargs)?;
                self.call(function, &args, &kwargs)?
            }
            Expr::Not(inner) => Val::Bool(!self.eval(inner)?.truthy()),
            Expr::Neg(inner) => match self.eval(inner)? {
                Val::Int(n) => n.checked_neg().map_or(Val::Float(-(n as f64)), Val::Int),
                Val::Float(f) => Val::Float(-f),
                Val::Bool(b) => Val::Int(-i64::from(b)),
                other => {
                    return Err(fail(format!(
                        "bad operand type for unary -: '{}'",
                        other.type_name()
                    )));
                }
            },
            Expr::And(a, b) => {
                let a = self.eval(a)?;
                if a.truthy() { self.eval(b)? } else { a }
            }
            Expr::Or(a, b) => {
                let a = self.eval(a)?;
                if a.truthy() { a } else { self.eval(b)? }
            }
            Expr::Compare(first, rest) => {
                let mut left = self.eval(first)?;
                for (cmp, right) in rest {
                    let right = self.eval(right)?;
                    let holds = match cmp {
                        Cmp::Eq => equal(&left, &right),
                        Cmp::Ne => !equal(&left, &right),
                        Cmp::Lt => order(&left, &right)? == Ordering::Less,
                        Cmp::Le => order(&left, &right)? != Ordering::Greater,
                        Cmp::Gt => order(&left, &right)? == Ordering::Greater,
                        Cmp::Ge => order(&left, &right)? != Ordering::Less,
                        Cmp::In => contains(&right, &left)?,
                        Cmp::NotIn => !contains(&right, &left)?,
                    };
                    if !holds {
                        return Ok(Val::Bool(false));
                    }
                    left = right;
                }
                Val::Bool(true)
            }
            Expr::Binary(a, op, b) => {
                let a = self.eval(a)?;
                let b = self.eval(b)?;
                arithmetic(*op, &a, &b)?
            }
            Expr::Cond(then, test, other) => {
                if self.eval(test)?.truthy() {
                    self.eval(then)?
                } else {
                    match other {
                        Some(other) => self.eval(other)?,
                        None => Val::Undefined,
                    }
                }
            }
            Expr::Comp {
                element,
                vars,
                iter,
                filter,
            } => {
                let items = self.eval(iter)?.items()?;
                let mut out = Vec::new();
                let base = self.vars.len();
                for item in items {
                    self.bind(vars, item)?;
                    let keep = match filter {
                        Some(f) => self.eval(f)?.truthy(),
                        None => true,
                    };
                    if keep {
                        out.push(self.eval(element)?);
                    }
                    self.vars.truncate(base);
                }
                Val::List(out)
            }
            Expr::Test(value, test, negated) => {
                let value = self.eval(value)?;
                let holds = match test.as_str() {
                    "None" | "none" => value == Val::None,
                    "True" | "true" => value == Val::Bool(true),
                    "False" | "false" => value == Val::Bool(false),
                    "defined" => value != Val::Undefined,
                    "undefined" => value == Val::Undefined,
                    "string" => matches!(value, Val::Str(_)),
                    "number" => value.number().is_some(),
                    other => return Err(fail(format!("No test named '{other}'"))),
                };
                Val::Bool(holds != *negated)
            }
            Expr::Filter(value, name, args, kwargs) => {
                let value = self.eval(value)?;
                let args = self.all(args)?;
                let kwargs = self.named(kwargs)?;
                crate::template::filter(name, value, &args, &kwargs)?
            }
        })
    }

    fn index(&mut self, object: &Val, index: &Val) -> Result<Val> {
        let position = |len: usize| -> Option<usize> {
            let Val::Int(i) = index else { return None };
            let len = i64::try_from(len).ok()?;
            let i = if *i < 0 { i + len } else { *i };
            usize::try_from(i).ok()
        };
        let found = match object {
            Val::Dict(_) => object.get(&index.text()).cloned(),
            Val::List(items) => position(items.len()).and_then(|i| items.get(i).cloned()),
            Val::Str(s) => position(s.chars().count())
                .and_then(|i| s.chars().nth(i))
                .map(|c| Val::Str(c.to_string())),
            _ => None,
        };
        match found {
            Some(v) => Ok(v),
            None if self.lenient => Ok(Val::Undefined),
            None => Err(fail(format!("key or index {} not found", index.repr()))),
        }
    }

    fn call(&mut self, function: &Expr, args: &[Val], kwargs: &[(String, Val)]) -> Result<Val> {
        match function {
            Expr::Attr(object, name) => {
                let object = self.eval(object)?;
                if let Val::Module(path) = &object {
                    return self.module_function(path, name, args, kwargs);
                }
                match value_method(&object, name, args) {
                    Some(out) => out,
                    None => Err(fail(format!(
                        "'{}' object has no method '{name}'",
                        object.type_name()
                    ))),
                }
            }
            Expr::Name(name) if self.lookup(name).is_none() => self.builtin(name, args, kwargs),
            _ => Err(fail("object is not callable")),
        }
    }

    fn module_function(
        &mut self,
        path: &str,
        name: &str,
        args: &[Val],
        kwargs: &[(String, Val)],
    ) -> Result<Val> {
        match (path, name) {
            ("frappe.db", "get_value") => {
                let doctype = arg(args, 0).text();
                let field = param(args, kwargs, 2, "fieldname").map_or_else(|| "name".into(), |f| f.text());
                let row = self.find(&doctype, &arg(args, 1))?;
                Ok(row
                    .and_then(|r| r.get(&field).map(Val::from_json))
                    .unwrap_or(Val::None))
            }
            ("frappe.db", "exists") => {
                let doctype = arg(args, 0).text();
                let row = self.find(&doctype, &arg(args, 1))?;
                Ok(row
                    .and_then(|r| r.get("name").map(Val::from_json))
                    .unwrap_or(Val::None))
            }
            ("frappe.utils" | "frappe", _) => self.builtin(name, args, kwargs),
            _ => Err(fail(format!("'{path}.{name}' is not available"))),
        }
    }

    /// Baris pertama `doctype` menurut nama atau dict filter kesamaan.
    fn find(&mut self, doctype: &str, filters: &Val) -> Result<Option<Row>> {
        let owned: Vec<(String, Value)> = match filters {
            Val::Dict(items) => items.iter().map(|(k, v)| (k.clone(), v.to_json())).collect(),
            other => vec![("name".into(), other.to_json())],
        };
        self.ctx.doctype(doctype)?;
        let filters: Vec<(&str, Value)> = owned.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
        Ok(self.ctx.store.find(doctype, &filters)?.into_iter().next())
    }

    fn date(&self, value: &Val) -> NaiveDate {
        dates::getdate(&value.to_json()).unwrap_or_else(|| self.ctx.now().date())
    }

    fn builtin(&mut self, name: &str, args: &[Val], kwargs: &[(String, Val)]) -> Result<Val> {
        let first = arg(args, 0);
        Ok(match name {
            "len" => {
                let n = match &first {
                    Val::Str(s) => s.chars().count(),
                    Val::List(items) => items.len(),
                    Val::Dict(items) => items.len(),
                    Val::Undefined => 0,
                    other => {
                        return Err(fail(format!(
                            "object of type '{}' has no len()",
                            other.type_name()
                        )));
                    }
                };
                Val::Int(i64::try_from(n).unwrap_or(i64::MAX))
            }
            "int" | "cint" => Val::Int(to_int(&first)),
            "float" => Val::Float(to_float(&first)),
            "flt" => {
                let value = to_float(&first);
                match param(args, kwargs, 1, "precision") {
                    Some(p) if p != Val::None => Val::Float(round(value, to_int(&p))),
                    _ => Val::Float(value),
                }
            }
            "str" => Val::Str(first.text()),
            "cstr" => Val::Str(if first == Val::None {
                String::new()
            } else {
                first.text()
            }),
            "bool" => Val::Bool(first.truthy()),
            "abs" => match first.number() {
                Some(Num::Int(n)) => Val::Int(n.saturating_abs()),
                Some(Num::Float(f)) => Val::Float(f.abs()),
                None => {
                    return Err(fail(format!(
                        "bad operand type for abs(): '{}'",
                        first.type_name()
                    )));
                }
            },
            "round" => match param(args, kwargs, 1, "ndigits") {
                Some(p) if p != Val::None => Val::Float(round(to_float(&first), to_int(&p))),
                _ => match first.number() {
                    Some(Num::Int(n)) => Val::Int(n),
                    _ => Val::Int(to_int(&Val::Float(to_float(&first).round_ties_even()))),
                },
            },
            "min" | "max" => {
                let items = if args.len() == 1 {
                    first.items()?
                } else {
                    args.to_vec()
                };
                let want = if name == "min" {
                    Ordering::Less
                } else {
                    Ordering::Greater
                };
                let mut items = items.into_iter();
                let Some(mut best) = items.next() else {
                    return Err(fail(format!("{name}() arg is an empty sequence")));
                };
                for item in items {
                    if order(&item, &best)? == want {
                        best = item;
                    }
                }
                best
            }
            "sum" => {
                let mut total = param(args, kwargs, 1, "start").unwrap_or(Val::Int(0));
                for item in first.items()? {
                    total = arithmetic(Bin::Add, &total, &item)?;
                }
                total
            }
            "any" => Val::Bool(first.items()?.iter().any(Val::truthy)),
            "all" => Val::Bool(first.items()?.iter().all(Val::truthy)),
            "list" => Val::List(first.items()?),
            "sorted" => {
                let mut items = first.items()?;
                let mut failed = None;
                items.sort_by(|a, b| {
                    order(a, b).unwrap_or_else(|e| {
                        failed = Some(e);
                        Ordering::Equal
                    })
                });
                if let Some(e) = failed {
                    return Err(e);
                }
                if param(args, kwargs, 1, "reverse").is_some_and(|v| v.truthy()) {
                    items.reverse();
                }
                Val::List(items)
            }
            "range" => {
                let (start, stop) = match args.len() {
                    1 => (0, to_int(&first)),
                    _ => (to_int(&first), to_int(&arg(args, 1))),
                };
                let step = args.get(2).map_or(1, to_int);
                if step == 0 {
                    return Err(fail("range() arg 3 must not be zero"));
                }
                let mut out = Vec::new();
                let mut i = start;
                while (step > 0 && i < stop) || (step < 0 && i > stop) {
                    if out.len() >= MAX_ITEMS {
                        return Err(fail("range() result is too large"));
                    }
                    out.push(Val::Int(i));
                    i = i.saturating_add(step);
                }
                Val::List(out)
            }
            "nowdate" | "today" => iso(self.ctx.now().date()),
            "now" | "now_datetime" => Val::Str(self.ctx.now().format("%Y-%m-%d %H:%M:%S%.6f").to_string()),
            "getdate" => iso(self.date(&first)),
            "add_days" => iso(dates::add_days(self.date(&first), to_int(&arg(args, 1)))),
            "add_months" => iso(dates::add_months(self.date(&first), to_int(&arg(args, 1)))),
            "add_years" => iso(dates::add_months(
                self.date(&first),
                to_int(&arg(args, 1)).saturating_mul(12),
            )),
            "date_diff" => Val::Int(dates::date_diff(self.date(&first), self.date(&arg(args, 1)))),
            other => {
                return Err(Error::validation_kind(
                    "NameError",
                    format!("name '{other}' is not defined"),
                ));
            }
        })
    }
}

fn evaluate(ctx: &mut Ctx<'_>, expression: &str, locals: &Row) -> Result<Val> {
    let mut parser = Parser::new(expression.trim(), false)?;
    let expr = parser.expression()?;
    parser.end()?;
    let vars = locals
        .iter()
        .map(|(k, v)| (k.clone(), Val::from_json(v)))
        .collect();
    Env {
        ctx,
        vars,
        lenient: false,
    }
    .eval(&expr)
}

/// `frappe.safe_eval(expression, None, locals)`. Dokumen di `locals` sebaiknya lewat [`doc_value`].
pub fn eval(ctx: &mut Ctx<'_>, expression: &str, locals: &Row) -> Result<Value> {
    Ok(evaluate(ctx, expression, locals)?.to_json())
}

/// Seperti [`eval`], hasilnya diuji kebenarannya seperti `if` Python.
pub fn matches(ctx: &mut Ctx<'_>, expression: &str, locals: &Row) -> Result<bool> {
    Ok(evaluate(ctx, expression, locals)?.truthy())
}

/// Periksa sintaks tanpa menjalankan (validasi field `condition`).
pub fn check(expression: &str) -> Result<()> {
    let mut parser = Parser::new(expression.trim(), false)?;
    parser.expression()?;
    parser.end()
}

/// Dokumen seperti `doc.as_dict()`: field angka yang tersimpan sebagai teks dijadikan angka menurut metadata,
/// termasuk di baris anak.
pub fn doc_value(ctx: &Ctx<'_>, doctype: &str, row: &Row) -> Result<Value> {
    let meta = ctx.doctype(doctype)?;
    let mut out = row.clone();
    out.insert("doctype".into(), Value::from(doctype));
    // `as_dict` memuat semua field: yang kosong `None`, Check 0, tabel kosong.
    for field in meta.value_fields() {
        out.entry(field.fieldname.as_str()).or_insert(Value::Null);
    }
    for (field, _) in meta.table_fields() {
        out.entry(field.fieldname.as_str())
            .or_insert_with(|| Value::Array(Vec::new()));
    }
    for field in &meta.fields {
        let Some(value) = out.get_mut(&field.fieldname) else {
            continue;
        };
        if value.is_null() && field.fieldtype != FieldType::Check {
            continue;
        }
        match field.fieldtype {
            FieldType::Int | FieldType::LongInt | FieldType::Check => {
                *value = Value::from(num::cint(value, 0));
            }
            FieldType::Float | FieldType::Currency | FieldType::Percent => {
                let number: f64 = num::flt(value).to_string().parse().unwrap_or(0.0);
                *value = serde_json::to_value(number)?;
            }
            _ => {}
        }
    }
    for (field, child) in meta.table_fields() {
        let Some(Value::Array(items)) = out.get_mut(&field.fieldname) else {
            continue;
        };
        for item in items {
            if let Value::Object(item) = item {
                *item = match doc_value(ctx, child, item)? {
                    Value::Object(row) => row,
                    _ => Map::new(),
                };
            }
        }
    }
    Ok(Value::Object(out))
}
