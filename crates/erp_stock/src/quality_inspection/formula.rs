//! Rumus penerimaan Quality Inspection (`frappe.safe_eval` atas ekspresi Python).
//!
//! Yang didukung: angka, teks, `True`/`False`/`None`, tuple dan list, aritmetika (`+ - * / // % **`),
//! perbandingan berantai, `in`, `not in`, `is`, `and`/`or`/`not`, `a if b else c`, indeks, dan fungsi `int`,
//! `float`, `long`, `round` (satu-satunya global `safe_eval`). Konstruksi lain ditolak sebagai rumus salah.

/// Kegagalan evaluasi, sama pembagiannya dengan `set_status_based_on_acceptance_formula`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormulaError {
    /// `NameError`: nama yang tidak ada di data bacaan.
    Name(String),
    /// Sintaks, tipe, atau aritmetika salah.
    Invalid,
}

/// Nilai saat evaluasi.
#[derive(Debug, Clone, PartialEq)]
pub enum Operand {
    /// `None`.
    None,
    /// `True` / `False`.
    Bool(bool),
    /// `int`.
    Int(f64),
    /// `float`.
    Float(f64),
    /// `str`.
    Str(String),
    /// `tuple`.
    Tuple(Vec<Operand>),
    /// `list`.
    List(Vec<Operand>),
    /// Fungsi global.
    Function(&'static str),
}

impl Operand {
    /// Kebenaran Python.
    pub fn truthy(&self) -> bool {
        match self {
            Operand::None => false,
            Operand::Bool(b) => *b,
            Operand::Int(n) | Operand::Float(n) => *n != 0.0,
            Operand::Str(s) => !s.is_empty(),
            Operand::Tuple(v) | Operand::List(v) => !v.is_empty(),
            Operand::Function(_) => true,
        }
    }

    /// (nilai, apakah int) untuk angka dan bool.
    fn number(&self) -> Option<(f64, bool)> {
        match self {
            Operand::Bool(b) => Some((f64::from(u8::from(*b)), true)),
            Operand::Int(n) => Some((*n, true)),
            Operand::Float(n) => Some((*n, false)),
            _ => None,
        }
    }
}

type Eval = Result<Operand, FormulaError>;

const INVALID: FormulaError = FormulaError::Invalid;
/// Batas panjang hasil pengulangan teks/list agar rumus tidak menghabiskan memori.
const MAX_REPEAT: usize = 10_000;
const MAX_DEPTH: u32 = 100;

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Int(f64),
    Float(f64),
    Str(String),
    Name(String),
    Op(&'static str),
}

const OPERATORS: &[&str] = &[
    "**", "//", "==", "!=", "<=", ">=", "<", ">", "+", "-", "*", "/", "%", "(", ")", "[", "]", ",",
];

const RESERVED: &[&str] = &[
    "lambda", "for", "while", "yield", "await", "async", "def", "class", "import", "from", "as", "with",
    "return", "del", "global", "nonlocal", "pass", "break", "continue", "try", "except", "finally", "raise",
    "assert", "elif",
];

fn number_token(text: &str) -> Result<Token, FormulaError> {
    let chars: Vec<char> = text.chars().collect();
    for (i, c) in chars.iter().enumerate() {
        let digit = |j: Option<usize>| j.and_then(|j| chars.get(j)).is_some_and(char::is_ascii_digit);
        if *c == '_' && !(digit(i.checked_sub(1)) && digit(Some(i + 1))) {
            return Err(INVALID);
        }
    }
    let clean = text.replace('_', "");
    let integer = !clean.contains(['.', 'e', 'E']);
    if integer && clean.len() > 1 && clean.starts_with('0') && clean.bytes().any(|b| b != b'0') {
        return Err(INVALID);
    }
    let value: f64 = clean.parse().map_err(|_| INVALID)?;
    Ok(if integer {
        Token::Int(value)
    } else {
        Token::Float(value)
    })
}

fn tokenize(code: &str) -> Result<Vec<Token>, FormulaError> {
    let chars: Vec<char> = code.trim().chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
        } else if c.is_ascii_digit() || (c == '.' && chars.get(i + 1).is_some_and(char::is_ascii_digit)) {
            let start = i;
            while i < chars.len() {
                let d = chars[i];
                let sign = (d == '+' || d == '-') && matches!(chars[i - 1], 'e' | 'E');
                if d.is_ascii_alphanumeric() || d == '.' || d == '_' || sign {
                    i += 1;
                } else {
                    break;
                }
            }
            out.push(number_token(&chars[start..i].iter().collect::<String>())?);
        } else if c.is_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let name: String = chars[start..i].iter().collect();
            if RESERVED.contains(&name.as_str()) {
                return Err(INVALID);
            }
            out.push(Token::Name(name));
        } else if c == '\'' || c == '"' {
            i += 1;
            let mut text = String::new();
            loop {
                match chars.get(i) {
                    None | Some('\n') => return Err(INVALID),
                    Some(&q) if q == c => break,
                    Some('\\') => {
                        i += 1;
                        match chars.get(i) {
                            Some('n') => text.push('\n'),
                            Some('t') => text.push('\t'),
                            Some(&e @ ('\\' | '\'' | '"')) => text.push(e),
                            Some(&e) => {
                                text.push('\\');
                                text.push(e);
                            }
                            None => return Err(INVALID),
                        }
                    }
                    Some(&d) => text.push(d),
                }
                i += 1;
            }
            i += 1;
            out.push(Token::Str(text));
        } else {
            let rest: String = chars[i..chars.len().min(i + 2)].iter().collect();
            let op = OPERATORS
                .iter()
                .copied()
                .find(|o| rest.starts_with(o))
                .ok_or(INVALID)?;
            i += op.len();
            out.push(Token::Op(op));
        }
    }
    Ok(out)
}

#[derive(Debug, Clone)]
enum Node {
    Constant(Operand),
    Name(String),
    Tuple(Vec<Node>),
    List(Vec<Node>),
    Not(Box<Node>),
    Negate(Box<Node>),
    Plus(Box<Node>),
    Binary(&'static str, Box<Node>, Box<Node>),
    Compare(Box<Node>, Vec<(&'static str, Node)>),
    And(Vec<Node>),
    Or(Vec<Node>),
    Conditional(Box<Node>, Box<Node>, Box<Node>),
    Call(Box<Node>, Vec<Node>),
    Index(Box<Node>, Box<Node>),
}

struct Parser {
    tokens: Vec<Token>,
    at: usize,
    depth: u32,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at)
    }

    fn eat(&mut self, op: &str) -> bool {
        let found = matches!(self.peek(), Some(Token::Op(o)) if *o == op);
        self.at += usize::from(found);
        found
    }

    fn word(&mut self, word: &str) -> bool {
        let found = matches!(self.peek(), Some(Token::Name(n)) if n == word);
        self.at += usize::from(found);
        found
    }

    fn operator(&mut self, ops: &[&'static str]) -> Option<&'static str> {
        ops.iter().copied().find(|op| self.eat(op))
    }

    fn test(&mut self) -> Result<Node, FormulaError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(INVALID);
        }
        let mut node = self.or_test()?;
        if self.word("if") {
            let condition = self.or_test()?;
            if !self.word("else") {
                return Err(INVALID);
            }
            let other = self.test()?;
            node = Node::Conditional(Box::new(condition), Box::new(node), Box::new(other));
        }
        self.depth -= 1;
        Ok(node)
    }

    fn or_test(&mut self) -> Result<Node, FormulaError> {
        let mut parts = vec![self.and_test()?];
        while self.word("or") {
            parts.push(self.and_test()?);
        }
        Ok(if parts.len() == 1 {
            parts.remove(0)
        } else {
            Node::Or(parts)
        })
    }

    fn and_test(&mut self) -> Result<Node, FormulaError> {
        let mut parts = vec![self.not_test()?];
        while self.word("and") {
            parts.push(self.not_test()?);
        }
        Ok(if parts.len() == 1 {
            parts.remove(0)
        } else {
            Node::And(parts)
        })
    }

    fn not_test(&mut self) -> Result<Node, FormulaError> {
        if self.word("not") {
            self.depth += 1;
            if self.depth > MAX_DEPTH {
                return Err(INVALID);
            }
            let inner = self.not_test()?;
            self.depth -= 1;
            return Ok(Node::Not(Box::new(inner)));
        }
        self.comparison()
    }

    fn comparison_operator(&mut self) -> Result<Option<&'static str>, FormulaError> {
        if let Some(op) = self.operator(&["==", "!=", "<=", ">=", "<", ">"]) {
            return Ok(Some(op));
        }
        if self.word("in") {
            return Ok(Some("in"));
        }
        if self.word("not") {
            return if self.word("in") {
                Ok(Some("not in"))
            } else {
                Err(INVALID)
            };
        }
        if self.word("is") {
            return Ok(Some(if self.word("not") { "is not" } else { "is" }));
        }
        Ok(None)
    }

    fn comparison(&mut self) -> Result<Node, FormulaError> {
        let first = self.arithmetic()?;
        let mut rest = Vec::new();
        while let Some(op) = self.comparison_operator()? {
            rest.push((op, self.arithmetic()?));
        }
        Ok(if rest.is_empty() {
            first
        } else {
            Node::Compare(Box::new(first), rest)
        })
    }

    fn arithmetic(&mut self) -> Result<Node, FormulaError> {
        let mut node = self.term()?;
        while let Some(op) = self.operator(&["+", "-"]) {
            node = Node::Binary(op, Box::new(node), Box::new(self.term()?));
        }
        Ok(node)
    }

    fn term(&mut self) -> Result<Node, FormulaError> {
        let mut node = self.factor()?;
        while let Some(op) = self.operator(&["*", "//", "/", "%"]) {
            node = Node::Binary(op, Box::new(node), Box::new(self.factor()?));
        }
        Ok(node)
    }

    fn factor(&mut self) -> Result<Node, FormulaError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(INVALID);
        }
        let node = if self.eat("-") {
            Node::Negate(Box::new(self.factor()?))
        } else if self.eat("+") {
            Node::Plus(Box::new(self.factor()?))
        } else {
            let base = self.primary()?;
            if self.eat("**") {
                Node::Binary("**", Box::new(base), Box::new(self.factor()?))
            } else {
                base
            }
        };
        self.depth -= 1;
        Ok(node)
    }

    /// Daftar ekspresi sampai `close`; `true` bila ada koma (tuple).
    fn items(&mut self, close: &str) -> Result<(Vec<Node>, bool), FormulaError> {
        let (mut items, mut comma) = (Vec::new(), false);
        while !self.eat(close) {
            items.push(self.test()?);
            if self.eat(",") {
                comma = true;
            } else if self.eat(close) {
                break;
            } else {
                return Err(INVALID);
            }
        }
        Ok((items, comma))
    }

    fn primary(&mut self) -> Result<Node, FormulaError> {
        let mut node = self.atom()?;
        loop {
            if self.eat("(") {
                let (args, _) = self.items(")")?;
                node = Node::Call(Box::new(node), args);
            } else if self.eat("[") {
                let (mut args, comma) = self.items("]")?;
                if args.is_empty() {
                    return Err(INVALID);
                }
                let index = if comma { Node::Tuple(args) } else { args.remove(0) };
                node = Node::Index(Box::new(node), Box::new(index));
            } else {
                return Ok(node);
            }
        }
    }

    fn atom(&mut self) -> Result<Node, FormulaError> {
        let token = self.peek().cloned().ok_or(INVALID)?;
        self.at += 1;
        Ok(match token {
            Token::Int(n) => Node::Constant(Operand::Int(n)),
            Token::Float(n) => Node::Constant(Operand::Float(n)),
            Token::Str(mut text) => {
                // teks bersebelahan digabung
                while let Some(Token::Str(next)) = self.peek() {
                    text.push_str(next);
                    self.at += 1;
                }
                Node::Constant(Operand::Str(text))
            }
            Token::Name(name) => match name.as_str() {
                "True" => Node::Constant(Operand::Bool(true)),
                "False" => Node::Constant(Operand::Bool(false)),
                "None" => Node::Constant(Operand::None),
                "and" | "or" | "not" | "in" | "is" | "if" | "else" => return Err(INVALID),
                _ => Node::Name(name),
            },
            Token::Op("(") => {
                let (mut items, comma) = self.items(")")?;
                if items.len() == 1 && !comma {
                    items.remove(0)
                } else {
                    Node::Tuple(items)
                }
            }
            Token::Op("[") => Node::List(self.items("]")?.0),
            Token::Op(_) => return Err(INVALID),
        })
    }
}

fn equal(a: &Operand, b: &Operand) -> bool {
    match (a, b) {
        (Operand::Tuple(x), Operand::Tuple(y)) | (Operand::List(x), Operand::List(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(x, y)| equal(x, y))
        }
        _ => match (a.number(), b.number()) {
            (Some((x, _)), Some((y, _))) => x == y,
            _ => a == b,
        },
    }
}

fn order(a: &Operand, b: &Operand) -> Result<Option<std::cmp::Ordering>, FormulaError> {
    match (a, b) {
        (Operand::Str(x), Operand::Str(y)) => Ok(Some(x.cmp(y))),
        (Operand::Tuple(x), Operand::Tuple(y)) | (Operand::List(x), Operand::List(y)) => {
            match x.iter().zip(y).find(|(x, y)| !equal(x, y)) {
                Some((x, y)) => order(x, y),
                None => Ok(Some(x.len().cmp(&y.len()))),
            }
        }
        _ => match (a.number(), b.number()) {
            (Some((x, _)), Some((y, _))) => Ok(x.partial_cmp(&y)),
            _ => Err(INVALID),
        },
    }
}

fn compare(op: &str, a: &Operand, b: &Operand) -> Result<bool, FormulaError> {
    use std::cmp::Ordering::{Equal, Greater, Less};
    Ok(match op {
        "==" => equal(a, b),
        "!=" => !equal(a, b),
        "in" | "not in" => {
            let found = match b {
                Operand::Tuple(items) | Operand::List(items) => items.iter().any(|i| equal(a, i)),
                Operand::Str(text) => match a {
                    Operand::Str(part) => text.contains(part.as_str()),
                    _ => return Err(INVALID),
                },
                _ => return Err(INVALID),
            };
            found == (op == "in")
        }
        "is" | "is not" => {
            let same = match (a, b) {
                (Operand::None, Operand::None) => true,
                (Operand::Bool(x), Operand::Bool(y)) => x == y,
                (Operand::None | Operand::Bool(_), _) | (_, Operand::None | Operand::Bool(_)) => false,
                _ => return Err(INVALID),
            };
            same == (op == "is")
        }
        _ => {
            let found = order(a, b)?;
            match op {
                "<" => found == Some(Less),
                "<=" => matches!(found, Some(Less | Equal)),
                ">" => found == Some(Greater),
                _ => matches!(found, Some(Greater | Equal)),
            }
        }
    })
}

/// `divmod` float Python (hasil bagi dibulatkan ke bawah, sisa setanda pembagi).
fn divmod(a: f64, b: f64) -> (f64, f64) {
    let mut rest = a % b;
    let mut div = (a - rest) / b;
    if rest != 0.0 && (b < 0.0) != (rest < 0.0) {
        rest += b;
        div -= 1.0;
    }
    let mut floor = div.floor();
    if div - floor > 0.5 {
        floor += 1.0;
    }
    (floor, rest)
}

fn repeat(value: &Operand, times: f64) -> Eval {
    let times = times.max(0.0) as usize;
    let fits = |len: usize| len.checked_mul(times).filter(|n| *n <= MAX_REPEAT).ok_or(INVALID);
    Ok(match value {
        Operand::Str(s) => {
            fits(s.len())?;
            Operand::Str(s.repeat(times))
        }
        Operand::Tuple(v) | Operand::List(v) => {
            let len = fits(v.len())?;
            let items = v.iter().cycle().take(len).cloned().collect();
            if matches!(value, Operand::Tuple(_)) {
                Operand::Tuple(items)
            } else {
                Operand::List(items)
            }
        }
        _ => return Err(INVALID),
    })
}

fn binary(op: &str, a: Operand, b: Operand) -> Eval {
    if let (Some((x, x_int)), Some((y, y_int))) = (a.number(), b.number()) {
        let int = x_int && y_int;
        let typed = |v: f64, int: bool| if int { Operand::Int(v) } else { Operand::Float(v) };
        return Ok(match op {
            "+" => typed(x + y, int),
            "-" => typed(x - y, int),
            "*" => typed(x * y, int),
            "/" | "//" | "%" if y == 0.0 => return Err(INVALID),
            "/" => Operand::Float(x / y),
            "//" => typed(divmod(x, y).0, int),
            "%" => typed(divmod(x, y).1, int),
            _ => {
                if x == 0.0 && y < 0.0 {
                    return Err(INVALID);
                }
                let value = x.powf(y);
                // hasil kompleks atau terlalu besar
                if value.is_nan() || (value.is_infinite() && x.is_finite() && y.is_finite()) {
                    return Err(INVALID);
                }
                typed(value, int && y >= 0.0)
            }
        });
    }
    match (op, a, b) {
        ("+", Operand::Str(x), Operand::Str(y)) => Ok(Operand::Str(x + &y)),
        ("+", Operand::Tuple(mut x), Operand::Tuple(y)) => {
            x.extend(y);
            Ok(Operand::Tuple(x))
        }
        ("+", Operand::List(mut x), Operand::List(y)) => {
            x.extend(y);
            Ok(Operand::List(x))
        }
        ("*", value, count @ (Operand::Int(_) | Operand::Bool(_)))
        | ("*", count @ (Operand::Int(_) | Operand::Bool(_)), value) => {
            repeat(&value, count.number().map_or(0.0, |n| n.0))
        }
        // `"teks" % []` mengembalikan teksnya; bentuk format lain tidak didukung
        ("%", Operand::Str(x), Operand::List(_)) if !x.contains('%') => Ok(Operand::Str(x)),
        _ => Err(INVALID),
    }
}

/// `float(str)` Python: spasi pinggir, `_` di antara digit, `inf`, dan `nan` diterima.
pub(crate) fn python_float(text: &str) -> Option<f64> {
    let text = text.trim();
    let chars: Vec<char> = text.chars().collect();
    for (i, c) in chars.iter().enumerate() {
        let digit = |j: Option<usize>| j.and_then(|j| chars.get(j)).is_some_and(char::is_ascii_digit);
        if *c == '_' && !(digit(i.checked_sub(1)) && digit(Some(i + 1))) {
            return None;
        }
    }
    text.replace('_', "").parse().ok()
}

fn call(function: &str, args: &[Operand]) -> Eval {
    match (function, args) {
        ("float", []) => Ok(Operand::Float(0.0)),
        ("float", [Operand::Str(s)]) => python_float(s).map(Operand::Float).ok_or(INVALID),
        ("float", [v]) => v.number().map(|(n, _)| Operand::Float(n)).ok_or(INVALID),
        ("int" | "long", []) => Ok(Operand::Int(0.0)),
        ("int" | "long", [Operand::Str(s)]) => {
            let digits = s.trim();
            let digits = digits.strip_prefix(['+', '-']).unwrap_or(digits);
            if !digits.starts_with(|c: char| c.is_ascii_digit())
                || !digits.chars().all(|c| c.is_ascii_digit() || c == '_')
            {
                return Err(INVALID);
            }
            python_float(s).map(Operand::Int).ok_or(INVALID)
        }
        ("int" | "long", [v]) => match v.number() {
            Some((n, _)) if n.is_finite() => Ok(Operand::Int(n.trunc() + 0.0)),
            _ => Err(INVALID),
        },
        ("round", [v]) | ("round", [v, Operand::None]) => match v.number() {
            Some((n, _)) if n.is_finite() => Ok(Operand::Int(n.round_ties_even() + 0.0)),
            _ => Err(INVALID),
        },
        ("round", [v, digits @ (Operand::Int(_) | Operand::Bool(_))]) => {
            let (n, int) = v.number().ok_or(INVALID)?;
            let digits = digits.number().map_or(0.0, |d| d.0);
            if digits < 0.0 {
                let scale = 10f64.powf(-digits);
                let value = (n / scale).round_ties_even() * scale;
                return Ok(if int {
                    Operand::Int(value)
                } else {
                    Operand::Float(value)
                });
            }
            if int {
                return Ok(Operand::Int(n));
            }
            let places = digits.min(100.0) as usize;
            format!("{n:.places$}")
                .parse()
                .map(Operand::Float)
                .map_err(|_| INVALID)
        }
        _ => Err(INVALID),
    }
}

fn evaluate_all(nodes: &[Node], data: &[(String, Operand)]) -> Result<Vec<Operand>, FormulaError> {
    nodes.iter().map(|n| evaluate_node(n, data)).collect()
}

fn evaluate_node(node: &Node, data: &[(String, Operand)]) -> Eval {
    Ok(match node {
        Node::Constant(value) => value.clone(),
        Node::Name(name) => match data.iter().find(|(k, _)| k == name) {
            Some((_, value)) => value.clone(),
            None => match name.as_str() {
                "int" => Operand::Function("int"),
                "float" => Operand::Function("float"),
                "long" => Operand::Function("long"),
                "round" => Operand::Function("round"),
                _ => return Err(FormulaError::Name(name.clone())),
            },
        },
        Node::Tuple(items) => Operand::Tuple(evaluate_all(items, data)?),
        Node::List(items) => Operand::List(evaluate_all(items, data)?),
        Node::Not(inner) => Operand::Bool(!evaluate_node(inner, data)?.truthy()),
        Node::Negate(inner) => match evaluate_node(inner, data)?.number() {
            Some((n, true)) => Operand::Int(0.0 - n),
            Some((n, false)) => Operand::Float(-n),
            None => return Err(INVALID),
        },
        Node::Plus(inner) => match evaluate_node(inner, data)?.number() {
            Some((n, true)) => Operand::Int(n),
            Some((n, false)) => Operand::Float(n),
            None => return Err(INVALID),
        },
        Node::Binary(op, left, right) => {
            let left = evaluate_node(left, data)?;
            binary(op, left, evaluate_node(right, data)?)?
        }
        Node::Compare(first, rest) => {
            let mut left = evaluate_node(first, data)?;
            for (op, right) in rest {
                let right = evaluate_node(right, data)?;
                if !compare(op, &left, &right)? {
                    return Ok(Operand::Bool(false));
                }
                left = right;
            }
            Operand::Bool(true)
        }
        Node::And(parts) | Node::Or(parts) => {
            let stop_on = matches!(node, Node::Or(_));
            let mut value = Operand::None;
            for part in parts {
                value = evaluate_node(part, data)?;
                if value.truthy() == stop_on {
                    break;
                }
            }
            value
        }
        Node::Conditional(condition, then, other) => {
            if evaluate_node(condition, data)?.truthy() {
                evaluate_node(then, data)?
            } else {
                evaluate_node(other, data)?
            }
        }
        Node::Call(function, args) => {
            let function = evaluate_node(function, data)?;
            let args = evaluate_all(args, data)?;
            match function {
                Operand::Function(name) => call(name, &args)?,
                _ => return Err(INVALID),
            }
        }
        Node::Index(target, index) => {
            let target = evaluate_node(target, data)?;
            let index = match evaluate_node(index, data)? {
                Operand::Int(n) => n,
                Operand::Bool(b) => f64::from(u8::from(b)),
                _ => return Err(INVALID),
            };
            let position = |len: usize| {
                let at = if index < 0.0 { index + len as f64 } else { index };
                (at >= 0.0 && at < len as f64)
                    .then_some(at as usize)
                    .ok_or(INVALID)
            };
            match target {
                Operand::Str(s) => {
                    let chars: Vec<char> = s.chars().collect();
                    Operand::Str(chars[position(chars.len())?].to_string())
                }
                Operand::Tuple(v) | Operand::List(v) => v[position(v.len())?].clone(),
                _ => return Err(INVALID),
            }
        }
    })
}

/// `frappe.safe_eval(code, None, data)`.
pub fn evaluate(code: &str, data: &[(String, Operand)]) -> Result<Operand, FormulaError> {
    let mut parser = Parser {
        tokens: tokenize(code)?,
        at: 0,
        depth: 0,
    };
    let node = parser.test()?;
    // koma di luar kurung membuat tuple
    let node = if parser.eat(",") {
        let mut items = vec![node];
        while parser.peek().is_some() {
            items.push(parser.test()?);
            if !parser.eat(",") {
                break;
            }
        }
        Node::Tuple(items)
    } else {
        node
    };
    if parser.peek().is_some() {
        return Err(INVALID);
    }
    evaluate_node(&node, data)
}
