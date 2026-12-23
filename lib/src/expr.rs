//! # Rule expressions — a CEL subset for `when:`.
//!
//! A rule may carry a `when:` expression beside (or instead of) its `match`
//! map: the rule takes an event only when the expression is `true`. The
//! language is a subset of CEL (the Common Expression Language), compiled
//! when the rules file is read — a rules file with an expression that does
//! not compile does not hold (`aoex crlt check rules`, CRLT1001E).
//!
//! - values: strings (`'…'` or `"…"`), numbers, `true`, `false`, `null`,
//!   lists `[a, b]`;
//! - attributes: `attrs.name`, `attrs["name-with-dashes"]`, or the bare
//!   name; an attribute the event lacks is `null`;
//! - operators: `==` `!=` `<` `<=` `>` `>=` `in` `!` `&&` `||`, parentheses;
//! - functions: `has(attrs.x)`, `size(x)`, `int(x)`, `double(x)`,
//!   `string(x)`; methods `x.startsWith(s)`, `x.endsWith(s)`,
//!   `x.contains(s)`, `x.matches('regex')` (the pattern a literal, compiled
//!   with the rules), `x.size()`.
//!
//! Attributes are strings; a comparison of a string with a number compares
//! numerically when the string reads as a number (`attrs.latency_ms > 500`).
//! An expression that cannot be evaluated for an event (a number expected,
//! a string found) is not `true`: the rule does not take the event. `&&`
//! and `||` absorb such an error when the other side decides (CEL's rule).
//!
//! ```
//! use crlt_lib::expr::Expr;
//! use crlt_lib::correlate::Event;
//! let x = Expr::parse(r#"severity in ["E", "W"] && int(attrs.latency_ms) > 500 && !attrs.host.startsWith("test")"#).unwrap();
//! let at = chrono::Utc::now();
//! let e = Event::new("a", at).attr("severity", "E").attr("latency_ms", "900").attr("host", "web1");
//! assert!(x.eval(&e));
//! assert!(!x.eval(&e.clone().attr("host", "test-web1")));
//! ```

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::correlate::Event;

/// A compiled expression: its source (what is written back) and its tree.
#[derive(Clone)]
pub struct Expr {
    src: String,
    node: Node,
}

impl Expr {
    /// Compile an expression.
    pub fn parse(src: &str) -> Result<Self, String> {
        let toks = lex(src)?;
        let mut p = Parser { toks, pos: 0 };
        let node = p.expr()?;
        if p.pos != p.toks.len() {
            return Err(format!("unexpected {} at the end", p.toks[p.pos]));
        }
        Ok(Self { src: src.to_string(), node })
    }

    /// The expression as written.
    pub fn source(&self) -> &str {
        &self.src
    }

    /// Is the expression `true` for this event?
    pub fn eval(&self, e: &Event) -> bool {
        matches!(eval(&self.node, e), Ok(Val::Bool(true)))
    }
}

impl fmt::Debug for Expr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Expr({:?})", self.src)
    }
}

impl PartialEq for Expr {
    fn eq(&self, o: &Self) -> bool {
        self.src == o.src
    }
}
impl Eq for Expr {}

impl Serialize for Expr {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.src)
    }
}

impl<'de> Deserialize<'de> for Expr {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Expr::parse(&s).map_err(|e| serde::de::Error::custom(format!("when '{s}': {e}")))
    }
}

// ── values ─────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
enum Val {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    List(Vec<Val>),
}

impl Val {
    fn num(&self) -> Option<f64> {
        match self {
            Val::Num(n) => Some(*n),
            Val::Str(s) => s.trim().parse().ok(),
            _ => None,
        }
    }
}

/// An evaluation error (the expression is not `true` for the event).
type R = Result<Val, ()>;

fn equal(a: &Val, b: &Val) -> bool {
    match (a, b) {
        (Val::Num(_), Val::Str(_)) | (Val::Str(_), Val::Num(_)) => matches!((a.num(), b.num()), (Some(x), Some(y)) if x == y),
        (Val::List(x), Val::List(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| equal(p, q)),
        _ => a == b,
    }
}

// ── the tree ───────────────────────────────────────────────────────────

#[derive(Clone)]
enum Node {
    Lit(Val),
    Attr(String),
    List(Vec<Node>),
    Not(Box<Node>),
    And(Box<Node>, Box<Node>),
    Or(Box<Node>, Box<Node>),
    Cmp(Cmp, Box<Node>, Box<Node>),
    In(Box<Node>, Box<Node>),
    Has(String),
    Call(Func, Box<Node>),
    Method(Box<Node>, Method, Box<Node>),
    Matches(Box<Node>, regex::Regex),
}

#[derive(Clone, Copy)]
enum Cmp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Clone, Copy)]
enum Func {
    Size,
    Int,
    Double,
    Str,
}

#[derive(Clone, Copy)]
enum Method {
    StartsWith,
    EndsWith,
    Contains,
}

fn eval(n: &Node, e: &Event) -> R {
    Ok(match n {
        Node::Lit(v) => v.clone(),
        Node::Attr(k) => e.attrs.get(k).map_or(Val::Null, |v| Val::Str(v.clone())),
        Node::List(l) => Val::List(l.iter().map(|x| eval(x, e)).collect::<Result<_, _>>()?),
        Node::Not(x) => match eval(x, e)? {
            Val::Bool(b) => Val::Bool(!b),
            _ => return Err(()),
        },
        Node::And(a, b) => match (eval(a, e), eval(b, e)) {
            (Ok(Val::Bool(false)), _) | (_, Ok(Val::Bool(false))) => Val::Bool(false),
            (Ok(Val::Bool(true)), Ok(Val::Bool(true))) => Val::Bool(true),
            _ => return Err(()),
        },
        Node::Or(a, b) => match (eval(a, e), eval(b, e)) {
            (Ok(Val::Bool(true)), _) | (_, Ok(Val::Bool(true))) => Val::Bool(true),
            (Ok(Val::Bool(false)), Ok(Val::Bool(false))) => Val::Bool(false),
            _ => return Err(()),
        },
        Node::Cmp(op, a, b) => {
            let (a, b) = (eval(a, e)?, eval(b, e)?);
            Val::Bool(match op {
                Cmp::Eq => equal(&a, &b),
                Cmp::Ne => !equal(&a, &b),
                _ => {
                    let ord = match (a.num(), b.num(), &a, &b) {
                        (Some(x), Some(y), _, _) => x.partial_cmp(&y).ok_or(())?,
                        (_, _, Val::Str(x), Val::Str(y)) => x.cmp(y),
                        _ => return Err(()),
                    };
                    match op {
                        Cmp::Lt => ord.is_lt(),
                        Cmp::Le => ord.is_le(),
                        Cmp::Gt => ord.is_gt(),
                        _ => ord.is_ge(),
                    }
                }
            })
        }
        Node::In(a, l) => match (eval(a, e)?, eval(l, e)?) {
            (a, Val::List(l)) => Val::Bool(l.iter().any(|x| equal(&a, x))),
            _ => return Err(()),
        },
        Node::Has(k) => Val::Bool(e.attrs.contains_key(k)),
        Node::Call(f, x) => {
            let v = eval(x, e)?;
            match f {
                Func::Size => match v {
                    Val::Str(s) => Val::Num(s.chars().count() as f64),
                    Val::List(l) => Val::Num(l.len() as f64),
                    _ => return Err(()),
                },
                Func::Int => Val::Num(v.num().ok_or(())?.trunc()),
                Func::Double => Val::Num(v.num().ok_or(())?),
                Func::Str => match v {
                    Val::Str(s) => Val::Str(s),
                    Val::Num(n) => Val::Str(if n.fract() == 0.0 { format!("{}", n as i64) } else { n.to_string() }),
                    Val::Bool(b) => Val::Str(b.to_string()),
                    _ => return Err(()),
                },
            }
        }
        Node::Method(x, m, arg) => match (eval(x, e)?, eval(arg, e)?) {
            (Val::Str(s), Val::Str(a)) => Val::Bool(match m {
                Method::StartsWith => s.starts_with(&a),
                Method::EndsWith => s.ends_with(&a),
                Method::Contains => s.contains(&a),
            }),
            _ => return Err(()),
        },
        Node::Matches(x, re) => match eval(x, e)? {
            Val::Str(s) => Val::Bool(re.is_match(&s)),
            _ => return Err(()),
        },
    })
}

// ── lexer ──────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Ident(String),
    Str(String),
    Num(f64),
    P(&'static str),
}

impl fmt::Display for Tok {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Tok::Ident(s) => write!(f, "'{s}'"),
            Tok::Str(s) => write!(f, "the string {s:?}"),
            Tok::Num(n) => write!(f, "the number {n}"),
            Tok::P(p) => write!(f, "'{p}'"),
        }
    }
}

fn lex(src: &str) -> Result<Vec<Tok>, String> {
    let c: Vec<char> = src.chars().collect();
    let mut i = 0;
    let mut out = Vec::new();
    while i < c.len() {
        let ch = c[i];
        if ch.is_whitespace() {
            i += 1;
        } else if ch == '"' || ch == '\'' {
            let mut s = String::new();
            i += 1;
            loop {
                match c.get(i) {
                    None => return Err("a string is not closed".into()),
                    Some(&q) if q == ch => break,
                    Some('\\') => {
                        i += 1;
                        match c.get(i) {
                            Some('n') => s.push('\n'),
                            Some('t') => s.push('\t'),
                            Some(&x) => s.push(x),
                            None => return Err("a string is not closed".into()),
                        }
                    }
                    Some(&x) => s.push(x),
                }
                i += 1;
            }
            i += 1;
            out.push(Tok::Str(s));
        } else if ch.is_ascii_digit() || (ch == '.' && c.get(i + 1).is_some_and(char::is_ascii_digit)) {
            let start = i;
            while i < c.len() && (c[i].is_ascii_digit() || c[i] == '.') {
                i += 1;
            }
            let s: String = c[start..i].iter().collect();
            out.push(Tok::Num(s.parse().map_err(|_| format!("bad number '{s}'"))?));
        } else if ch.is_alphabetic() || ch == '_' {
            let start = i;
            while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_') {
                i += 1;
            }
            out.push(Tok::Ident(c[start..i].iter().collect()));
        } else {
            let two: String = c[i..(i + 2).min(c.len())].iter().collect();
            let p = ["&&", "||", "==", "!=", "<=", ">="].into_iter().find(|p| *p == two);
            if let Some(p) = p {
                out.push(Tok::P(p));
                i += 2;
            } else {
                let p = ["(", ")", "[", "]", ",", ".", "!", "<", ">", "-"].into_iter().find(|p| p.starts_with(ch)).ok_or_else(|| format!("unexpected '{ch}'"))?;
                out.push(Tok::P(p));
                i += 1;
            }
        }
    }
    Ok(out)
}

// ── parser ─────────────────────────────────────────────────────────────

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }

    fn peek_at(&self, n: usize) -> Option<&Tok> {
        self.toks.get(self.pos + n)
    }

    fn eat(&mut self, p: &str) -> bool {
        if matches!(self.peek(), Some(Tok::P(x)) if *x == p) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn need(&mut self, p: &str) -> Result<(), String> {
        if self.eat(p) {
            Ok(())
        } else {
            Err(match self.peek() {
                Some(t) => format!("expected '{p}', found {t}"),
                None => format!("expected '{p}' at the end"),
            })
        }
    }

    fn expr(&mut self) -> Result<Node, String> {
        let mut l = self.and()?;
        while self.eat("||") {
            l = Node::Or(Box::new(l), Box::new(self.and()?));
        }
        Ok(l)
    }

    fn and(&mut self) -> Result<Node, String> {
        let mut l = self.cmp()?;
        while self.eat("&&") {
            l = Node::And(Box::new(l), Box::new(self.cmp()?));
        }
        Ok(l)
    }

    fn cmp(&mut self) -> Result<Node, String> {
        let l = self.unary()?;
        let op = match self.peek() {
            Some(Tok::P("==")) => Some(Cmp::Eq),
            Some(Tok::P("!=")) => Some(Cmp::Ne),
            Some(Tok::P("<")) => Some(Cmp::Lt),
            Some(Tok::P("<=")) => Some(Cmp::Le),
            Some(Tok::P(">")) => Some(Cmp::Gt),
            Some(Tok::P(">=")) => Some(Cmp::Ge),
            Some(Tok::Ident(s)) if s == "in" => {
                self.pos += 1;
                return Ok(Node::In(Box::new(l), Box::new(self.unary()?)));
            }
            _ => None,
        };
        match op {
            Some(op) => {
                self.pos += 1;
                Ok(Node::Cmp(op, Box::new(l), Box::new(self.unary()?)))
            }
            None => Ok(l),
        }
    }

    fn unary(&mut self) -> Result<Node, String> {
        if self.eat("!") {
            return Ok(Node::Not(Box::new(self.unary()?)));
        }
        if self.eat("-") {
            return match self.toks.get(self.pos).cloned() {
                Some(Tok::Num(n)) => {
                    self.pos += 1;
                    self.postfix(Node::Lit(Val::Num(-n)))
                }
                _ => Err("'-' only before a number".into()),
            };
        }
        let p = self.primary()?;
        self.postfix(p)
    }

    fn postfix(&mut self, mut n: Node) -> Result<Node, String> {
        while matches!(self.peek(), Some(Tok::P("."))) {
            self.pos += 1;
            let Some(Tok::Ident(m)) = self.peek().cloned() else { return Err("expected a method name after '.'".into()) };
            self.pos += 1;
            self.need("(")?;
            n = match m.as_str() {
                "size" => {
                    self.need(")")?;
                    Node::Call(Func::Size, Box::new(n))
                }
                "matches" => {
                    let Some(Tok::Str(pat)) = self.peek().cloned() else { return Err("matches() takes a string literal (the pattern)".into()) };
                    self.pos += 1;
                    self.need(")")?;
                    let re = regex::Regex::new(&pat).map_err(|e| format!("bad pattern '{pat}': {e}"))?;
                    Node::Matches(Box::new(n), re)
                }
                "startsWith" | "endsWith" | "contains" => {
                    let a = self.expr()?;
                    self.need(")")?;
                    let m = match m.as_str() {
                        "startsWith" => Method::StartsWith,
                        "endsWith" => Method::EndsWith,
                        _ => Method::Contains,
                    };
                    Node::Method(Box::new(n), m, Box::new(a))
                }
                other => return Err(format!("unknown method '{other}' (startsWith, endsWith, contains, matches, size)")),
            };
        }
        Ok(n)
    }

    /// `attrs.x`, `attrs["x"]`, or a bare `x` — after the identifier was
    /// read.
    fn attr_after(&mut self, id: String) -> Result<String, String> {
        if id != "attrs" {
            return Ok(id);
        }
        if matches!(self.peek(), Some(Tok::P("."))) && matches!(self.peek_at(1), Some(Tok::Ident(_))) && !matches!(self.peek_at(2), Some(Tok::P("("))) {
            self.pos += 1;
            let Some(Tok::Ident(k)) = self.peek().cloned() else { unreachable!() };
            self.pos += 1;
            return Ok(k);
        }
        if self.eat("[") {
            let Some(Tok::Str(k)) = self.peek().cloned() else { return Err("attrs[…] takes a string".into()) };
            self.pos += 1;
            self.need("]")?;
            return Ok(k);
        }
        Err("'attrs' alone is no value — attrs.<name> or attrs[\"<name>\"]".into())
    }

    fn primary(&mut self) -> Result<Node, String> {
        let Some(t) = self.peek().cloned() else { return Err("the expression ends too early".into()) };
        self.pos += 1;
        match t {
            Tok::Str(s) => Ok(Node::Lit(Val::Str(s))),
            Tok::Num(n) => Ok(Node::Lit(Val::Num(n))),
            Tok::P("(") => {
                let n = self.expr()?;
                self.need(")")?;
                Ok(n)
            }
            Tok::P("[") => {
                let mut l = Vec::new();
                if !self.eat("]") {
                    loop {
                        l.push(self.expr()?);
                        if self.eat("]") {
                            break;
                        }
                        self.need(",")?;
                    }
                }
                Ok(Node::List(l))
            }
            Tok::Ident(id) => match id.as_str() {
                "true" => Ok(Node::Lit(Val::Bool(true))),
                "false" => Ok(Node::Lit(Val::Bool(false))),
                "null" => Ok(Node::Lit(Val::Null)),
                "has" | "size" | "int" | "double" | "string" if matches!(self.peek(), Some(Tok::P("("))) => {
                    self.pos += 1;
                    if id == "has" {
                        let Some(Tok::Ident(a)) = self.peek().cloned() else { return Err("has() takes an attribute (has(attrs.x))".into()) };
                        self.pos += 1;
                        let k = self.attr_after(a)?;
                        self.need(")")?;
                        return Ok(Node::Has(k));
                    }
                    let a = self.expr()?;
                    self.need(")")?;
                    let f = match id.as_str() {
                        "size" => Func::Size,
                        "int" => Func::Int,
                        "double" => Func::Double,
                        _ => Func::Str,
                    };
                    Ok(Node::Call(f, Box::new(a)))
                }
                _ if matches!(self.peek(), Some(Tok::P("("))) => Err(format!("unknown function '{id}' (has, size, int, double, string)")),
                _ => Ok(Node::Attr(self.attr_after(id)?)),
            },
            other => Err(format!("unexpected {other}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev() -> Event {
        Event::new("e", chrono::Utc::now()).attr("severity", "E").attr("latency_ms", "900").attr("host", "web1").attr("x-y", "z")
    }

    fn t(src: &str) -> bool {
        Expr::parse(src).unwrap().eval(&ev())
    }

    #[test]
    fn comparisons_logic_and_lists() {
        assert!(t(r#"severity == "E""#));
        assert!(t("attrs.severity != 'W'"));
        assert!(t("latency_ms > 500 && latency_ms <= 900"));
        assert!(!t("latency_ms < 100"));
        assert!(t("int(attrs.latency_ms) >= 900.0"));
        assert!(t(r#"severity in ["E", "W"]"#));
        assert!(!t(r#"!(severity in ["E", "W"])"#));
        assert!(t("host < 'zz'"));
        assert!(t(r#"attrs["x-y"] == "z""#));
        assert!(t("-1 < 0"));
        assert!(t("false || true"));
    }

    #[test]
    fn functions_and_methods() {
        assert!(t("has(attrs.host) && !has(attrs.ticket)"));
        assert!(t("host.startsWith('web') && host.endsWith('1') && host.contains('eb')"));
        assert!(t(r#"host.matches("^web[0-9]+$")"#));
        assert!(t("size(host) == 4 && host.size() == 4"));
        assert!(t("string(int(latency_ms)) == '900'"));
        assert!(t("double('1.5') == 1.5"));
    }

    #[test]
    fn missing_attributes_and_errors_are_not_true() {
        assert!(t("ticket == null"));
        assert!(!t("ticket > 5"));
        assert!(!t("host > 5"));
        // CEL absorbs an error when the other side decides
        assert!(!t("host > 5 && true"));
        assert!(t("host > 5 || true"));
        assert!(!t("severity"));
    }

    #[test]
    fn bad_expressions_do_not_compile() {
        for bad in ["", "severity ==", "(a", "a.frobnicate('x')", "nope(1)", "host.matches(x)", "host.matches('(')", "'open", "attrs", "a $ b", "a b"] {
            assert!(Expr::parse(bad).is_err(), "{bad} compiled");
        }
        let x = Expr::parse("a == 'b'").unwrap();
        assert_eq!(x.source(), "a == 'b'");
        assert_eq!(serde_json::to_value(&x).unwrap(), "a == 'b'");
    }
}
