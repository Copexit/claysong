//! A row's sentences as data (`mod.toml`'s `hintWhen`, `textWhen`, `lockedWhen`, and `hideWhen`, `valueFrom`,
//! `restartWhen`): a tiny expression over named facts ([`super::facts`]), and the texts it picks.
//!
//! An expression: whole numbers, quoted strings (`"..."` or `'...'`), names (`value`, another setting's key,
//! `status.fgMaker`, `caps.microphone`, `env.RX_VK_ASYNC`, a computed fact), `( )`, `!`, unary `-`, `* / %`, `+ -`,
//! `== != < <= > >=`, `&&`, `||`, and the functions `bit(a, mask)` (`a & mask` is not 0), `min(a, b)`, `max(a, b)`.
//! A name with no value is 0. A string is true when not empty, a number when not 0.
//!
//! A rule: `{ when = "<expression>", text = "<English, letter-exact: the menu's strings are keyed by it>",
//! vars = [<expression or nested { text, vars } or { from }>, ...] }`, or `from = "<a text fact>"` in place of `text`.
//! `when` left out is always; a rule with only a `when` keeps the row's own and stops the rules after it. The first rule
//! whose `when` holds wins.

use serde_json::{Value as J, json};

/// Longest expression or text, in bytes.
pub const WHEN_MAX: usize = 512;
/// Most rules in one list.
pub const RULES_MAX: usize = 64;

/// A value an expression makes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Val {
    /// A whole number.
    Int(i64),
    /// A string.
    Str(String),
}

impl Val {
    /// Its truth: a number not 0, a string not empty.
    #[must_use]
    pub fn truth(&self) -> bool {
        match self {
            Val::Int(i) => *i != 0,
            Val::Str(s) => !s.is_empty(),
        }
    }

    fn int(&self) -> i64 {
        match self {
            Val::Int(i) => *i,
            Val::Str(s) => i64::from(!s.is_empty()),
        }
    }
}

/// What gives the names their values.
pub trait Names {
    /// A name's value; `None` none (0).
    fn get(&self, name: &str) -> Option<Val>;
    /// A text fact's text (`from`), as a worded text (`{ key, vars }`); `None` none.
    fn text(&self, name: &str) -> Option<J> {
        let _ = name;
        None
    }
}

/// A parsed expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expr {
    /// A value.
    Lit(Val),
    /// A name.
    Name(String),
    /// `!a`.
    Not(Box<Expr>),
    /// `-a`.
    Neg(Box<Expr>),
    /// `a op b`.
    Bin(Op, Box<Expr>, Box<Expr>),
    /// `f(a, b)`.
    Call(Func, Box<Expr>, Box<Expr>),
}

/// A binary operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    /// `||`.
    Or,
    /// `&&`.
    And,
    /// `==`.
    Eq,
    /// `!=`.
    Ne,
    /// `<`.
    Lt,
    /// `<=`.
    Le,
    /// `>`.
    Gt,
    /// `>=`.
    Ge,
    /// `+`.
    Add,
    /// `-`.
    Sub,
    /// `*`.
    Mul,
    /// `/` (0 by 0: 0).
    Div,
    /// `%` (by 0: 0).
    Rem,
}

/// A function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Func {
    /// `bit(a, mask)`: `a & mask` not 0.
    Bit,
    /// `min(a, b)`.
    Min,
    /// `max(a, b)`.
    Max,
}

impl Expr {
    /// `s` parsed; `Err` with why.
    pub fn parse(s: &str) -> Result<Self, String> {
        if s.len() > WHEN_MAX {
            return Err(format!("an expression is at most {WHEN_MAX} bytes"));
        }
        let toks = lex(s)?;
        let mut p = Parser { toks, at: 0 };
        let e = p.or()?;
        if p.at != p.toks.len() {
            return Err(format!("\"{s}\": unexpected {:?}", p.toks[p.at]));
        }
        Ok(e)
    }

    /// Its value with `n`'s names.
    #[must_use]
    pub fn eval(&self, n: &dyn Names) -> Val {
        match self {
            Expr::Lit(v) => v.clone(),
            Expr::Name(k) => n.get(k).unwrap_or(Val::Int(0)),
            Expr::Not(a) => Val::Int(i64::from(!a.eval(n).truth())),
            Expr::Neg(a) => Val::Int(a.eval(n).int().wrapping_neg()),
            Expr::Bin(Op::Or, a, b) => Val::Int(i64::from(a.eval(n).truth() || b.eval(n).truth())),
            Expr::Bin(Op::And, a, b) => Val::Int(i64::from(a.eval(n).truth() && b.eval(n).truth())),
            Expr::Bin(op, a, b) => {
                let (a, b) = (a.eval(n), b.eval(n));
                if let (Val::Str(x), Val::Str(y), Op::Eq | Op::Ne) = (&a, &b, op) {
                    return Val::Int(i64::from((x == y) == (*op == Op::Eq)));
                }
                let (x, y) = (a.int(), b.int());
                Val::Int(match op {
                    Op::Eq => i64::from(x == y),
                    Op::Ne => i64::from(x != y),
                    Op::Lt => i64::from(x < y),
                    Op::Le => i64::from(x <= y),
                    Op::Gt => i64::from(x > y),
                    Op::Ge => i64::from(x >= y),
                    Op::Add => x.wrapping_add(y),
                    Op::Sub => x.wrapping_sub(y),
                    Op::Mul => x.wrapping_mul(y),
                    Op::Div => x.checked_div(y).unwrap_or(0),
                    Op::Rem => x.checked_rem(y).unwrap_or(0),
                    Op::Or | Op::And => unreachable!(),
                })
            }
            Expr::Call(f, a, b) => {
                let (x, y) = (a.eval(n).int(), b.eval(n).int());
                Val::Int(match f {
                    Func::Bit => i64::from(x & y != 0),
                    Func::Min => x.min(y),
                    Func::Max => x.max(y),
                })
            }
        }
    }

    /// Each name it reads, into `out`.
    pub fn names(&self, out: &mut Vec<String>) {
        match self {
            Expr::Lit(_) => {}
            Expr::Name(k) => out.push(k.clone()),
            Expr::Not(a) | Expr::Neg(a) => a.names(out),
            Expr::Bin(_, a, b) | Expr::Call(_, a, b) => {
                a.names(out);
                b.names(out);
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Int(i64),
    Str(String),
    Name(String),
    Sym(&'static str),
}

fn lex(s: &str) -> Result<Vec<Tok>, String> {
    const SYMS: [&str; 19] =
        ["&&", "||", "==", "!=", "<=", ">=", "<", ">", "!", "(", ")", ",", "+", "-", "*", "/", "%", "&", "|"];
    let b = s.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
        } else if c.is_ascii_digit() {
            let j = (i..b.len()).find(|&j| !b[j].is_ascii_digit()).unwrap_or(b.len());
            out.push(Tok::Int(s[i..j].parse().map_err(|_| format!("\"{s}\": a number too large"))?));
            i = j;
        } else if c == b'"' || c == b'\'' {
            let j = (i + 1..b.len()).find(|&j| b[j] == c).ok_or_else(|| format!("\"{s}\": a string not closed"))?;
            out.push(Tok::Str(s[i + 1..j].to_owned()));
            i = j + 1;
        } else if c.is_ascii_alphabetic() || c == b'_' {
            let j = (i..b.len())
                .find(|&j| !(b[j].is_ascii_alphanumeric() || b[j] == b'_' || b[j] == b'.'))
                .unwrap_or(b.len());
            out.push(Tok::Name(s[i..j].to_owned()));
            i = j;
        } else if let Some(sym) = SYMS.iter().find(|y| s[i..].starts_with(**y)) {
            if *sym == "&" || *sym == "|" {
                return Err(format!("\"{s}\": `{sym}` alone is none: bit(a, mask), && or ||"));
            }
            out.push(Tok::Sym(sym));
            i += sym.len();
        } else {
            return Err(format!("\"{s}\": unexpected `{}`", char::from(c)));
        }
    }
    Ok(out)
}

struct Parser {
    toks: Vec<Tok>,
    at: usize,
}

impl Parser {
    fn eat(&mut self, sym: &str) -> bool {
        if matches!(self.toks.get(self.at), Some(Tok::Sym(s)) if *s == sym) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    fn bin(&mut self, ops: &[(&str, Op)], next: fn(&mut Self) -> Result<Expr, String>) -> Result<Expr, String> {
        let mut e = next(self)?;
        'more: loop {
            for (sym, op) in ops {
                if self.eat(sym) {
                    e = Expr::Bin(*op, Box::new(e), Box::new(next(self)?));
                    continue 'more;
                }
            }
            return Ok(e);
        }
    }

    fn or(&mut self) -> Result<Expr, String> {
        self.bin(&[("||", Op::Or)], Self::and)
    }

    fn and(&mut self) -> Result<Expr, String> {
        self.bin(&[("&&", Op::And)], Self::cmp)
    }

    fn cmp(&mut self) -> Result<Expr, String> {
        let a = self.sum()?;
        for (sym, op) in [("==", Op::Eq), ("!=", Op::Ne), ("<=", Op::Le), (">=", Op::Ge), ("<", Op::Lt), (">", Op::Gt)]
        {
            if self.eat(sym) {
                return Ok(Expr::Bin(op, Box::new(a), Box::new(self.sum()?)));
            }
        }
        Ok(a)
    }

    fn sum(&mut self) -> Result<Expr, String> {
        self.bin(&[("+", Op::Add), ("-", Op::Sub)], Self::prod)
    }

    fn prod(&mut self) -> Result<Expr, String> {
        self.bin(&[("*", Op::Mul), ("/", Op::Div), ("%", Op::Rem)], Self::unary)
    }

    fn unary(&mut self) -> Result<Expr, String> {
        if self.eat("!") {
            return Ok(Expr::Not(Box::new(self.unary()?)));
        }
        if self.eat("-") {
            return Ok(Expr::Neg(Box::new(self.unary()?)));
        }
        self.primary()
    }

    fn primary(&mut self) -> Result<Expr, String> {
        let t = self.toks.get(self.at).cloned().ok_or("an expression ends too soon")?;
        self.at += 1;
        match t {
            Tok::Int(i) => Ok(Expr::Lit(Val::Int(i))),
            Tok::Str(s) => Ok(Expr::Lit(Val::Str(s))),
            Tok::Name(n) if n == "true" => Ok(Expr::Lit(Val::Int(1))),
            Tok::Name(n) if n == "false" => Ok(Expr::Lit(Val::Int(0))),
            Tok::Name(n) if self.eat("(") => {
                let f = match n.as_str() {
                    "bit" => Func::Bit,
                    "min" => Func::Min,
                    "max" => Func::Max,
                    _ => return Err(format!("no function {n}(): bit, min, max")),
                };
                let a = self.or()?;
                if !self.eat(",") {
                    return Err(format!("{n}() takes two values"));
                }
                let b = self.or()?;
                if !self.eat(")") {
                    return Err(format!("{n}(): a `)` missing"));
                }
                Ok(Expr::Call(f, Box::new(a), Box::new(b)))
            }
            Tok::Name(n) => Ok(Expr::Name(n)),
            Tok::Sym("(") => {
                let e = self.or()?;
                if !self.eat(")") {
                    return Err("a `)` missing".into());
                }
                Ok(e)
            }
            t => Err(format!("unexpected {t:?}")),
        }
    }
}

/// A text a rule makes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Out {
    /// English (a strings key) with its values.
    Text(String, Vec<Var>),
    /// A text fact's text.
    From(String),
    /// The row's own (a rule with only a `when`: it stops the rules after it).
    Own,
}

/// One value of a text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Var {
    /// An expression's value.
    Expr(Expr),
    /// A text of its own (translated on its own).
    Text(Out),
}

/// One rule: a text when its expression holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    /// `None`: always.
    pub when: Option<Expr>,
    /// What it says.
    pub out: Out,
}

impl Out {
    fn of(o: &serde_json::Map<String, J>) -> Result<Self, String> {
        match (o.get("text"), o.get("from")) {
            (Some(J::String(t)), None) => {
                if t.len() > WHEN_MAX * 2 || t.chars().any(|c| c.is_control() && c != '\n') {
                    return Err("a rule's \"text\" is at most 1024 bytes, with no control character".into());
                }
                let vars = match o.get("vars") {
                    None => Vec::new(),
                    Some(J::Array(a)) => a.iter().map(Var::of).collect::<Result<_, _>>()?,
                    Some(_) => return Err("\"vars\" is a list".into()),
                };
                Ok(Out::Text(t.clone(), vars))
            }
            (None, Some(J::String(f))) if o.get("vars").is_none() => Ok(Out::From(f.clone())),
            (None, None) if o.get("vars").is_none() && o.contains_key("when") => Ok(Out::Own),
            _ => {
                Err("a rule has a \"text\" (with its \"vars\"), a \"from\" (a text fact), or only a \"when\" (its own)"
                    .into())
            }
        }
    }

    /// The worded text (`{ key, vars }`); `None` when a `from` has none.
    #[must_use]
    pub fn eval(&self, n: &dyn Names) -> Option<J> {
        match self {
            Out::Own => None,
            Out::From(f) => n.text(f),
            Out::Text(t, vars) => {
                let vars: Vec<J> = vars
                    .iter()
                    .map(|v| match v {
                        Var::Expr(e) => match e.eval(n) {
                            Val::Int(i) => json!(i),
                            Val::Str(s) => json!(s),
                        },
                        Var::Text(o) => o.eval(n).unwrap_or_else(|| json!({ "key": "", "vars": [] })),
                    })
                    .collect();
                Some(json!({ "key": t, "vars": vars }))
            }
        }
    }

    fn names(&self, out: &mut Vec<String>) {
        match self {
            Out::Own => {}
            Out::From(f) => out.push(f.clone()),
            Out::Text(_, vars) => {
                for v in vars {
                    match v {
                        Var::Expr(e) => e.names(out),
                        Var::Text(o) => o.names(out),
                    }
                }
            }
        }
    }

    /// Each English text it can say (its nested ones too), into `out`.
    pub fn texts<'a>(&'a self, out: &mut Vec<&'a str>) {
        if let Out::Text(t, vars) = self {
            out.push(t);
            for v in vars {
                if let Var::Text(o) = v {
                    o.texts(out);
                }
            }
        }
    }
}

impl Var {
    fn of(v: &J) -> Result<Self, String> {
        match v {
            J::String(e) => Ok(Var::Expr(Expr::parse(e)?)),
            J::Object(o) => Ok(Var::Text(Out::of(o)?)),
            _ => Err("a var is an expression (a string) or a text ({ text, vars } or { from })".into()),
        }
    }
}

impl Rule {
    /// A list of rules (`hintWhen` and the like) from `v`; `Err` with why.
    pub fn list(v: &J) -> Result<Vec<Rule>, String> {
        let a = v.as_array().filter(|a| (1..=RULES_MAX).contains(&a.len()));
        let a = a.ok_or_else(|| format!("a list of 1 to {RULES_MAX} rules"))?;
        a.iter()
            .map(|r| {
                let o = r.as_object().ok_or("a rule is { when, text, vars } or { when, from }")?;
                if let Some(k) = o.keys().find(|k| !["when", "text", "vars", "from"].contains(&k.as_str())) {
                    return Err(format!("a rule has no \"{k}\""));
                }
                let when = match o.get("when") {
                    None => None,
                    Some(J::String(w)) => Some(Expr::parse(w)?),
                    Some(_) => return Err("\"when\" is an expression, a string".into()),
                };
                Ok(Rule { when, out: Out::of(o)? })
            })
            .collect()
    }

    /// The first rule of `rules` that holds, worded.
    #[must_use]
    pub fn first(rules: &[Rule], n: &dyn Names) -> Option<J> {
        rules.iter().find(|r| r.when.as_ref().is_none_or(|w| w.eval(n).truth())).and_then(|r| r.out.eval(n))
    }

    /// Each name the rules read, into `out`.
    pub fn names_of(rules: &[Rule], out: &mut Vec<String>) {
        for r in rules {
            if let Some(w) = &r.when {
                w.names(out);
            }
            r.out.names(out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    struct M(HashMap<&'static str, Val>);
    impl Names for M {
        fn get(&self, name: &str) -> Option<Val> {
            self.0.get(name).cloned()
        }
    }

    fn ev(s: &str, m: &M) -> Val {
        Expr::parse(s).expect(s).eval(m)
    }

    #[test]
    fn expressions_read_as_written() {
        let m = M([("value", Val::Int(3)), ("status.fgBits", Val::Int(9)), ("name", Val::Str("x".into()))].into());
        assert_eq!(ev("value == 3 && bit(status.fgBits, 8)", &m), Val::Int(1));
        assert_eq!(ev("value + 2 * 3", &m), Val::Int(9));
        assert_eq!(ev("(value + 2) * 3", &m), Val::Int(15));
        assert_eq!(ev("-value / 2", &m), Val::Int(-1));
        assert_eq!(ev("value % 2 == 1 || nothing", &m), Val::Int(1));
        assert_eq!(ev("!nothing && name != ''", &m), Val::Int(1));
        assert_eq!(ev("name == \"x\"", &m), Val::Int(1));
        assert_eq!(ev("max(nothing, 1) + min(value, 2)", &m), Val::Int(3));
        assert_eq!(ev("value / 0", &m), Val::Int(0), "no panic");
        assert_eq!(ev("value >= 3 && value <= 3 && value > 2 && value < 4", &m), Val::Int(1));
        for bad in ["", "value ==", "value & 1", "f(1, 2)", "(value", "bit(1)", "'open", "value $ 1"] {
            assert!(Expr::parse(bad).is_err(), "{bad}");
        }
        let mut names = Vec::new();
        Expr::parse("bit(status.fgBits, 8) && dlss == 1").unwrap().names(&mut names);
        assert_eq!(names, ["status.fgBits", "dlss"]);
    }

    #[test]
    fn the_first_rule_that_holds_says_its_text() {
        let rules = Rule::list(&json!([
            { "when": "value == 0", "text": "Off" },
            { "when": "value < 0", "text": "TV waits %d ms", "vars": ["-value"] },
            { "text": "%s between", "vars": [{ "text": "Two made frames" }] },
        ]))
        .unwrap();
        let at = |v| Rule::first(&rules, &M([("value", Val::Int(v))].into()));
        assert_eq!(at(0), Some(json!({ "key": "Off", "vars": [] })));
        assert_eq!(at(-5), Some(json!({ "key": "TV waits %d ms", "vars": [5] })));
        assert_eq!(at(3), Some(json!({ "key": "%s between", "vars": [{ "key": "Two made frames", "vars": [] }] })));
        let own = Rule::list(&json!([{ "when": "value == 1" }, { "text": "B" }])).unwrap();
        assert_eq!(
            Rule::first(&own, &M([("value", Val::Int(1))].into())),
            None,
            "only a when: its own, the rest skipped"
        );
        assert!(Rule::list(&json!([{ "text": "a", "from": "b" }])).is_err(), "a text or a from");
        assert!(Rule::list(&json!([{}])).is_err(), "nothing");
        assert!(Rule::list(&json!([{ "text": "a", "whn": "1" }])).is_err(), "a misspelt field");
        assert!(Rule::list(&json!([])).is_err());
    }
}
