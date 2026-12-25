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
//!   with the rules), `x.size()`, `x.split(sep)` (a string as a list);
//! - macros over a list: `l.exists(v, cond)`, `l.all(v, cond)`,
//!   `l.map(v, expr)`, `l.filter(v, cond)` — `v` names the element inside;
//! - time: `event.at` is the event's time, `timestamp('2026-12-24T18:00:00Z')`
//!   or `timestamp(attrs.x)` reads an RFC 3339 time, `duration('5m')` is a
//!   number of seconds (`90s`, `10m`, `1h`, `1d`); timestamps compare, a
//!   timestamp minus a timestamp is seconds, a timestamp plus or minus
//!   seconds is a timestamp; `t.getHours()`, `t.getMinutes()`,
//!   `t.getDayOfWeek()` (0 = Sunday), `t.getDate()` (day of the month, from
//!   1), `t.getMonth()` (from 0), `t.getFullYear()` — all in UTC;
//! - arithmetic: `+` and `-` on numbers (and on timestamps as above), `+`
//!   joins two strings; `event.id` is the event's id.
//!
//! Attributes are strings; a comparison of a string with a number compares
//! numerically when the string reads as a number (`attrs.latency_ms > 500`).
//! An expression that cannot be evaluated for an event (a number expected,
//! a string found) is not `true`: the rule does not take the event. `&&`
//! and `||` absorb such an error when the other side decides (CEL's rule);
//! `exists` and `all` absorb it the same way when another element decides.
//! Not built: `exists_one`, maps, a time zone argument of the time methods,
//! `*` `/` `%`, the conditional `? :`.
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
        let mut p = Parser { toks, pos: 0, vars: Vec::new() };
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
        matches!(eval(&self.node, e, None), Ok(Val::Bool(true)))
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
    /// A point in time: milliseconds since the epoch (UTC).
    Time(i64),
}

/// A macro's variable and its value, and the scope around it.
struct Scope<'a> {
    name: &'a str,
    val: &'a Val,
    up: Option<&'a Scope<'a>>,
}

impl Scope<'_> {
    fn get(&self, name: &str) -> Option<&Val> {
        if self.name == name {
            Some(self.val)
        } else {
            self.up.and_then(|u| u.get(name))
        }
    }
}

fn time_of(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s.trim()).ok().map(|t| t.timestamp_millis())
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
    /// A macro's variable.
    Var(String),
    /// The event's time (`event.at`) and id (`event.id`).
    EventAt,
    EventId,
    Add(Box<Node>, Box<Node>),
    Sub(Box<Node>, Box<Node>),
    Macro(Macro, Box<Node>, String, Box<Node>),
    TimePart(Box<Node>, TimePart),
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
    Timestamp,
    Duration,
}

#[derive(Clone, Copy)]
enum Method {
    StartsWith,
    EndsWith,
    Contains,
    Split,
}

#[derive(Clone, Copy)]
enum Macro {
    Exists,
    All,
    Map,
    Filter,
}

#[derive(Clone, Copy)]
enum TimePart {
    Hours,
    Minutes,
    DayOfWeek,
    Date,
    Month,
    FullYear,
}

fn eval(n: &Node, e: &Event, s: Option<&Scope>) -> R {
    Ok(match n {
        Node::Lit(v) => v.clone(),
        Node::Attr(k) => e.attrs.get(k).map_or(Val::Null, |v| Val::Str(v.clone())),
        Node::List(l) => Val::List(l.iter().map(|x| eval(x, e, s)).collect::<Result<_, _>>()?),
        Node::Not(x) => match eval(x, e, s)? {
            Val::Bool(b) => Val::Bool(!b),
            _ => return Err(()),
        },
        Node::And(a, b) => match (eval(a, e, s), eval(b, e, s)) {
            (Ok(Val::Bool(false)), _) | (_, Ok(Val::Bool(false))) => Val::Bool(false),
            (Ok(Val::Bool(true)), Ok(Val::Bool(true))) => Val::Bool(true),
            _ => return Err(()),
        },
        Node::Or(a, b) => match (eval(a, e, s), eval(b, e, s)) {
            (Ok(Val::Bool(true)), _) | (_, Ok(Val::Bool(true))) => Val::Bool(true),
            (Ok(Val::Bool(false)), Ok(Val::Bool(false))) => Val::Bool(false),
            _ => return Err(()),
        },
        Node::Cmp(op, a, b) => {
            let (a, b) = (eval(a, e, s)?, eval(b, e, s)?);
            Val::Bool(match op {
                Cmp::Eq => equal(&a, &b),
                Cmp::Ne => !equal(&a, &b),
                _ => {
                    let ord = match (a.num(), b.num(), &a, &b) {
                        (_, _, Val::Time(x), Val::Time(y)) => x.cmp(y),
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
        Node::In(a, l) => match (eval(a, e, s)?, eval(l, e, s)?) {
            (a, Val::List(l)) => Val::Bool(l.iter().any(|x| equal(&a, x))),
            _ => return Err(()),
        },
        Node::Has(k) => Val::Bool(e.attrs.contains_key(k)),
        Node::Var(v) => s.and_then(|s| s.get(v)).cloned().ok_or(())?,
        Node::EventAt => Val::Time(e.at.timestamp_millis()),
        Node::EventId => Val::Str(e.id.clone()),
        Node::Add(a, b) => match (eval(a, e, s)?, eval(b, e, s)?) {
            (Val::Time(t), d) | (d, Val::Time(t)) if !matches!(d, Val::Time(_)) => Val::Time(t + (d.num().ok_or(())? * 1000.0) as i64),
            (Val::Str(x), Val::Str(y)) if x.trim().parse::<f64>().is_err() || y.trim().parse::<f64>().is_err() => Val::Str(x + &y),
            (a, b) => Val::Num(a.num().ok_or(())? + b.num().ok_or(())?),
        },
        Node::Sub(a, b) => match (eval(a, e, s)?, eval(b, e, s)?) {
            (Val::Time(x), Val::Time(y)) => Val::Num((x - y) as f64 / 1000.0),
            (Val::Time(t), d) => Val::Time(t - (d.num().ok_or(())? * 1000.0) as i64),
            (a, b) => Val::Num(a.num().ok_or(())? - b.num().ok_or(())?),
        },
        Node::Macro(m, list, var, body) => {
            let Val::List(items) = eval(list, e, s)? else { return Err(()) };
            let each = |v: &Val| eval(body, e, Some(&Scope { name: var, val: v, up: s }));
            match m {
                Macro::Map => Val::List(items.iter().map(each).collect::<Result<_, _>>()?),
                Macro::Filter => {
                    let mut out = Vec::new();
                    for v in &items {
                        match each(v)? {
                            Val::Bool(true) => out.push(v.clone()),
                            Val::Bool(false) => {}
                            _ => return Err(()),
                        }
                    }
                    Val::List(out)
                }
                // an element that decides absorbs another's error (as || and && do)
                Macro::Exists | Macro::All => {
                    let decides = matches!(m, Macro::Exists);
                    let mut failed = false;
                    for v in &items {
                        match each(v) {
                            Ok(Val::Bool(b)) if b == decides => return Ok(Val::Bool(decides)),
                            Ok(Val::Bool(_)) => {}
                            _ => failed = true,
                        }
                    }
                    if failed {
                        return Err(());
                    }
                    Val::Bool(!decides)
                }
            }
        }
        Node::TimePart(x, part) => {
            use chrono::{Datelike, TimeZone, Timelike};
            let Val::Time(ms) = eval(x, e, s)? else { return Err(()) };
            let t = chrono::Utc.timestamp_millis_opt(ms).single().ok_or(())?;
            Val::Num(match part {
                TimePart::Hours => t.hour() as f64,
                TimePart::Minutes => t.minute() as f64,
                TimePart::DayOfWeek => t.weekday().num_days_from_sunday() as f64,
                TimePart::Date => t.day() as f64,
                TimePart::Month => t.month0() as f64,
                TimePart::FullYear => t.year() as f64,
            })
        }
        Node::Call(f, x) => {
            let v = eval(x, e, s)?;
            match f {
                Func::Size => match v {
                    Val::Str(x) => Val::Num(x.chars().count() as f64),
                    Val::List(l) => Val::Num(l.len() as f64),
                    _ => return Err(()),
                },
                Func::Timestamp => match v {
                    Val::Time(t) => Val::Time(t),
                    Val::Str(x) => Val::Time(time_of(&x).ok_or(())?),
                    _ => return Err(()),
                },
                Func::Duration => match v {
                    Val::Str(x) => Val::Num(crate::correlate::parse_window(&x).map_err(|_| ())?.num_milliseconds() as f64 / 1000.0),
                    Val::Num(n) => Val::Num(n),
                    _ => return Err(()),
                },
                Func::Int => Val::Num(v.num().ok_or(())?.trunc()),
                Func::Double => Val::Num(v.num().ok_or(())?),
                Func::Str => match v {
                    Val::Str(x) => Val::Str(x),
                    Val::Num(n) => Val::Str(if n.fract() == 0.0 { format!("{}", n as i64) } else { n.to_string() }),
                    Val::Bool(b) => Val::Str(b.to_string()),
                    _ => return Err(()),
                },
            }
        }
        Node::Method(x, m, arg) => match (eval(x, e, s)?, eval(arg, e, s)?) {
            (Val::Str(x), Val::Str(a)) if matches!(m, Method::Split) => {
                if a.is_empty() {
                    return Err(());
                }
                Val::List(x.split(a.as_str()).map(|p| Val::Str(p.trim().to_string())).filter(|p| *p != Val::Str(String::new())).collect())
            }
            (Val::Str(x), Val::Str(a)) => Val::Bool(match m {
                Method::StartsWith => x.starts_with(&a),
                Method::EndsWith => x.ends_with(&a),
                Method::Contains => x.contains(&a),
                Method::Split => unreachable!("handled above"),
            }),
            _ => return Err(()),
        },
        Node::Matches(x, re) => match eval(x, e, s)? {
            Val::Str(x) => Val::Bool(re.is_match(&x)),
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
                let p = ["(", ")", "[", "]", ",", ".", "!", "<", ">", "-", "+"].into_iter().find(|p| p.starts_with(ch)).ok_or_else(|| format!("unexpected '{ch}'"))?;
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
    /// the macro variables in scope, innermost last
    vars: Vec<String>,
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

    fn sum(&mut self) -> Result<Node, String> {
        let mut l = self.unary()?;
        loop {
            if self.eat("+") {
                l = Node::Add(Box::new(l), Box::new(self.unary()?));
            } else if self.eat("-") {
                l = Node::Sub(Box::new(l), Box::new(self.unary()?));
            } else {
                return Ok(l);
            }
        }
    }

    fn cmp(&mut self) -> Result<Node, String> {
        let l = self.sum()?;
        let op = match self.peek() {
            Some(Tok::P("==")) => Some(Cmp::Eq),
            Some(Tok::P("!=")) => Some(Cmp::Ne),
            Some(Tok::P("<")) => Some(Cmp::Lt),
            Some(Tok::P("<=")) => Some(Cmp::Le),
            Some(Tok::P(">")) => Some(Cmp::Gt),
            Some(Tok::P(">=")) => Some(Cmp::Ge),
            Some(Tok::Ident(s)) if s == "in" => {
                self.pos += 1;
                return Ok(Node::In(Box::new(l), Box::new(self.sum()?)));
            }
            _ => None,
        };
        match op {
            Some(op) => {
                self.pos += 1;
                Ok(Node::Cmp(op, Box::new(l), Box::new(self.sum()?)))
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
                "startsWith" | "endsWith" | "contains" | "split" => {
                    let a = self.expr()?;
                    self.need(")")?;
                    let m = match m.as_str() {
                        "startsWith" => Method::StartsWith,
                        "endsWith" => Method::EndsWith,
                        "split" => Method::Split,
                        _ => Method::Contains,
                    };
                    Node::Method(Box::new(n), m, Box::new(a))
                }
                "exists" | "all" | "map" | "filter" => {
                    let Some(Tok::Ident(var)) = self.peek().cloned() else { return Err(format!("{m}() takes a variable name first: list.{m}(v, …)")) };
                    if ["attrs", "event", "true", "false", "null", "in"].contains(&var.as_str()) {
                        return Err(format!("'{var}' cannot name the variable of {m}()"));
                    }
                    self.pos += 1;
                    self.need(",")?;
                    self.vars.push(var.clone());
                    let body = self.expr();
                    self.vars.pop();
                    let body = body?;
                    self.need(")")?;
                    let k = match m.as_str() {
                        "exists" => Macro::Exists,
                        "all" => Macro::All,
                        "map" => Macro::Map,
                        _ => Macro::Filter,
                    };
                    Node::Macro(k, Box::new(n), var, Box::new(body))
                }
                "getHours" | "getMinutes" | "getDayOfWeek" | "getDate" | "getMonth" | "getFullYear" => {
                    if !matches!(self.peek(), Some(Tok::P(")"))) {
                        return Err(format!("{m}() takes no argument: the time is read in UTC"));
                    }
                    self.need(")")?;
                    let part = match m.as_str() {
                        "getHours" => TimePart::Hours,
                        "getMinutes" => TimePart::Minutes,
                        "getDayOfWeek" => TimePart::DayOfWeek,
                        "getDate" => TimePart::Date,
                        "getMonth" => TimePart::Month,
                        _ => TimePart::FullYear,
                    };
                    Node::TimePart(Box::new(n), part)
                }
                other => return Err(format!("unknown method '{other}' (startsWith, endsWith, contains, matches, size, split, exists, all, map, filter, getHours, getMinutes, getDayOfWeek, getDate, getMonth, getFullYear)")),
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
                _ if self.vars.contains(&id) => Ok(Node::Var(id)),
                "event" if matches!(self.peek(), Some(Tok::P("."))) && matches!(self.peek_at(1), Some(Tok::Ident(f)) if f == "at" || f == "id") && !matches!(self.peek_at(2), Some(Tok::P("("))) => {
                    let Some(Tok::Ident(f)) = self.peek_at(1).cloned() else { unreachable!() };
                    self.pos += 2;
                    Ok(if f == "at" { Node::EventAt } else { Node::EventId })
                }
                "has" | "size" | "int" | "double" | "string" | "timestamp" | "duration" if matches!(self.peek(), Some(Tok::P("("))) => {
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
                        "timestamp" => Func::Timestamp,
                        "duration" => Func::Duration,
                        _ => Func::Str,
                    };
                    // a literal time or duration that does not read is a rules error, not an event's
                    if let (Func::Timestamp | Func::Duration, Node::Lit(Val::Str(x))) = (f, &a) {
                        let ok = if matches!(f, Func::Timestamp) { time_of(x).is_some() } else { crate::correlate::parse_window(x).is_ok() };
                        if !ok {
                            return Err(format!("{id}('{x}'): {}", if matches!(f, Func::Timestamp) { "no RFC 3339 time (2026-12-24T18:00:00Z)" } else { "no duration (90s, 10m, 1h, 1d)" }));
                        }
                    }
                    Ok(Node::Call(f, Box::new(a)))
                }
                _ if matches!(self.peek(), Some(Tok::P("("))) => Err(format!("unknown function '{id}' (has, size, int, double, string, timestamp, duration)")),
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

    fn at(src: &str, when: &str, attrs: &[(&str, &str)]) -> bool {
        let mut e = Event::new("e1", chrono::DateTime::parse_from_rfc3339(when).unwrap().with_timezone(&chrono::Utc));
        for (k, v) in attrs {
            e = e.attr(*k, *v);
        }
        Expr::parse(src).unwrap().eval(&e)
    }

    #[test]
    fn macros_over_lists() {
        let a = [("tags", "db, prod ,eu"), ("codes", "500,502,200")];
        let w = "2026-12-24T18:30:00Z";
        assert!(at("tags.split(',').exists(t, t == 'prod')", w, &a));
        assert!(!at("tags.split(',').exists(t, t == 'test')", w, &a));
        assert!(at("tags.split(',').all(t, t.size() >= 2)", w, &a));
        assert!(!at("codes.split(',').all(c, int(c) >= 500)", w, &a));
        assert!(at("codes.split(',').filter(c, int(c) >= 500).size() == 2", w, &a));
        assert!(at("codes.split(',').map(c, int(c) >= 500) == [true, true, false]", w, &a));
        assert!(at("'p-prod' in tags.split(',').map(t, 'p-' + t)", w, &a));
        assert!(at("['E', 'W'].exists(s, s == severity)", w, &[("severity", "W")]));
        // nested, the inner variable shadows nothing of the outer
        assert!(at("tags.split(',').exists(t, codes.split(',').exists(c, c == '200' && t == 'eu'))", w, &a));
        // an element that decides absorbs another element's error
        assert!(at("['x', '7'].exists(v, int(v) > 5)", w, &[]));
        assert!(!at("['x', '7'].all(v, int(v) > 5)", w, &[]));
        assert!(!at("['x', '1'].exists(v, int(v) > 5)", w, &[]), "an error with no deciding element is not true");
        // an attribute named like a later variable is still the attribute outside the macro
        assert!(at("t == 'attr' && ['a'].exists(t, t == 'a')", w, &[("t", "attr")]));
        // not a list: not true
        assert!(!at("tags.exists(t, t == 'prod')", w, &a));
    }

    #[test]
    fn timestamps_and_durations() {
        let w = "2026-12-24T18:30:00Z"; // a Thursday
        let a = [("deadline", "2026-12-24T18:00:00Z"), ("started", "2026-12-24T18:10:00+00:00")];
        assert!(at("event.at > timestamp(attrs.deadline)", w, &a));
        assert!(at("event.at - timestamp(started) > duration('15m')", w, &a));
        assert!(!at("event.at - timestamp(started) > duration('1h')", w, &a));
        assert!(at("timestamp(deadline) + duration('30m') == event.at", w, &a));
        assert!(at("event.at - 1800 == timestamp('2026-12-24T19:00:00+01:00')", w, &a));
        assert!(at("event.at.getHours() == 18 && event.at.getMinutes() == 30 && event.at.getDayOfWeek() == 4", w, &a));
        assert!(at("event.at.getDate() == 24 && event.at.getMonth() == 11 && event.at.getFullYear() == 2026", w, &a));
        assert!(at("event.at.getHours() >= 18 || event.at.getDayOfWeek() in [0, 6]", w, &a), "outside working hours");
        assert!(at("event.id == 'e1'", w, &a));
        assert!(at("1 + 2 == 3 && 5 - 2 - 1 == 2 && latency + 1 > 10", w, &[("latency", "9.5")]));
        // an attribute that is no time: not true
        assert!(!at("event.at > timestamp(attrs.deadline)", w, &[("deadline", "soon")]));
        assert!(!at("event.at > timestamp(attrs.deadline)", w, &[]));
        // an attribute named event stays an attribute
        assert!(at("event == 'x'", w, &[("event", "x")]));
    }

    #[test]
    fn bad_macros_and_times_do_not_compile() {
        for bad in ["l.exists(x)", "l.exists('x', true)", "l.all(attrs, true)", "l.map(v, )", "timestamp('tomorrow')", "duration('5 parsecs')", "event.at.getHours(1)", "event.at.getHours('Europe/Berlin')", "a + ", "event.nope == 1 && event.at.nope()"] {
            assert!(Expr::parse(bad).is_err(), "{bad} compiled");
        }
        // the variable is gone after its macro
        let x = Expr::parse("['a'].exists(v, v == 'a') && v == 'attr'").unwrap();
        assert!(x.eval(&Event::new("e", chrono::Utc::now()).attr("v", "attr")));
    }

}
