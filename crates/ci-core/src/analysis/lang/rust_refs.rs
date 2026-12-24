//! Imports, references and declared types of a Rust file, for the symbol graph: one forward
//! scan over the tokens of each function and constant, with an explicit stack of brackets.
//! A wrong receiver type would make a false edge, so what is uncertain stays unknown.

use std::collections::HashMap;

use super::text::{blank_comments, mask_code, symbol_name, Flavor};
use super::SymbolSpan;
use crate::analysis::graph::{
    EdgeKind, ExtractedReferences, RawImport, Receiver, RefTarget, Root, Step, TypeFact,
    UnresolvedRef,
};

/// Longer chains, paths and types count as unknown; this keeps long inputs linear.
const MAX_STEPS: usize = 12;
const MAX_PATH: usize = 16;
const MAX_TYPE: usize = 200;

const KEYWORDS: [&str; 34] = [
    "as", "async", "await", "break", "const", "continue", "dyn", "else", "enum", "extern", "false",
    "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref",
    "return", "static", "struct", "trait", "true", "type", "unsafe", "use", "where", "while",
];

#[derive(Clone, Copy)]
struct Token<'a> {
    text: &'a str,
    line: usize,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn is_ident(t: &str) -> bool {
    t.starts_with(|c: char| c.is_alphabetic() || c == '_') && !KEYWORDS.contains(&t)
}

/// A name that may bind a local or name a function.
fn is_lower(t: &str) -> bool {
    is_ident(t) && t != "_" && t.starts_with(|c: char| c.is_lowercase() || c == '_')
}

fn is_screaming(t: &str) -> bool {
    t.len() > 1 && t.contains(char::is_uppercase) && !t.contains(char::is_lowercase) && is_ident(t)
}

/// The masked lines, with `"` where a literal was.
fn lines(source: &str) -> Vec<String> {
    let kept = blank_comments(source, Flavor::rust());
    let literal = |(m, k)| if m == k { m } else { '"' };
    mask_code(source, Flavor::rust())
        .iter()
        .zip(kept.lines())
        .map(|(m, k)| m.chars().zip(k.chars()).map(literal).collect())
        .collect()
}

/// Tokens of masked lines. A literal is one `"`, lifetimes are dropped and `r#x` is `x`,
/// unless `x` is a keyword.
fn tokenize(lines: &[String]) -> Vec<Token<'_>> {
    let mut out: Vec<Token> = Vec::new();
    for (n, line) in lines.iter().enumerate() {
        let mut rest = line.trim_start();
        while let Some(c) = rest.chars().next() {
            let word = |s: &str| s.find(|c| !is_word(c)).unwrap_or(s.len());
            let mut len = c.len_utf8();
            let raw = rest.strip_prefix("r#").filter(|r| r.starts_with(is_word));
            if let Some(raw) = raw {
                if KEYWORDS.contains(&&raw[..word(raw)]) {
                    len = 2 + word(raw);
                } else {
                    rest = raw;
                    continue;
                }
            } else if c == '\'' {
                len += word(&rest[1..]);
            } else if is_word(c) {
                len = word(rest);
                // `1.5` is one number; in `x.0.1` the dots are field accesses.
                let field = out.last().is_some_and(|t| t.text == ".");
                let tail = rest[len..].strip_prefix('.');
                if let Some(tail) = tail.filter(|t| t.starts_with(|d: char| d.is_ascii_digit())) {
                    if c.is_ascii_digit() && !field {
                        len += 1 + word(tail);
                    }
                }
            } else if ["::", "->", "=>", ".."].iter().any(|p| rest.starts_with(p)) {
                len = 2;
            }
            // A word right before a literal is its prefix: `b"x"`.
            let prefix = is_word(c) && rest[len..].starts_with('"');
            let again = c == '"' && out.last().is_some_and(|t| t.text == "\"");
            if c != '\'' && !prefix && !again {
                out.push(Token {
                    text: &rest[..len],
                    line: n + 1,
                });
            }
            rest = rest[len..].trim_start();
        }
    }
    out
}

/// `text` without the `r#` of raw identifiers.
fn plain(text: &str) -> String {
    text.replace("r#", "")
}

fn step(recv: Option<Receiver>, next: Step) -> Option<Receiver> {
    let mut recv = recv.filter(|r| r.steps.len() < MAX_STEPS)?;
    recv.steps.push(next);
    Some(recv)
}

fn typed(ty: Option<String>) -> Option<Receiver> {
    ty.map(|t| Receiver {
        root: Root::Type(t),
        steps: Vec::new(),
    })
}

fn item(path: Vec<&str>) -> Option<Receiver> {
    Some(Receiver {
        root: Root::Item(path.iter().map(|s| plain(s)).collect()),
        steps: Vec::new(),
    })
}

/// A range of token indices.
type Span = (usize, usize);

/// The names a pattern binds, and how they relate to the matched value.
#[derive(Default)]
struct Pattern<'a> {
    names: Vec<&'a str>,
    /// `None`: nothing is known; `Some(None)`: the value; `Some(step)`: one step from it.
    step: Option<Option<Step>>,
}

/// The bindings of a `let` or of a parameter.
struct Let<'a> {
    pattern: Pattern<'a>,
    /// The value when it is known early: a written type, or what stood before `else`.
    known: Option<Option<Receiver>>,
}

/// What an open bracket is.
#[derive(Default)]
enum Kind {
    /// Its value is the value of its contents.
    #[default]
    Group,
    /// Its value is known before the contents.
    Value(Option<Receiver>),
    /// Arguments of a method call: the receiver and the result.
    Method(Option<Receiver>, Option<Receiver>),
    Block,
    /// The body of a `match` over the value.
    Match(Option<Receiver>),
    /// `v[..]`: an element of `v`, or unknown when the index is a range.
    Index(Option<Receiver>),
    /// `matches!(value, pattern)`.
    Matches,
    /// The body of a local `impl` or `trait`; holds the outer `Self`.
    Impl(Option<String>),
}

#[derive(Default)]
struct Frame<'a> {
    kind: Kind,
    /// Names bound here, unbound when the bracket closes.
    bound: Vec<&'a str>,
    /// Names of closures and match arms, unbound at `;` or at the next arm.
    temp: Vec<&'a str>,
    /// The `let` that ends at `;`.
    pending: Option<Let<'a>>,
    /// Of `if let`, `while let`, `for` and nested functions: bound when a block opens.
    waiting: Vec<Let<'a>>,
    /// Bound by an earlier link of a `let` chain, for the rest of it and its block.
    chain: Vec<&'a str>,
    /// After `if`, `while`, `match`, `for`: the next `{` opens a block, not a struct literal.
    cond: bool,
    matching: bool,
    /// An operator made the type of the whole expression unknown.
    mixed: bool,
    arm_body: bool,
}

struct Scanner<'a> {
    tokens: Vec<Token<'a>>,
    pos: usize,
    end: usize,
    from: usize,
    /// The type of the enclosing `impl` / `trait`.
    owner: Option<String>,
    /// Generic parameters and their bounds, of the container and of the function.
    outer: HashMap<&'a str, Option<String>>,
    own: HashMap<&'a str, Option<String>>,
    /// The expression that has just ended.
    cur: Option<Receiver>,
    /// An expression has just ended, so `(` is a call, `[` an index, `|` an operator.
    ended: bool,
    frames: Vec<Frame<'a>>,
    locals: HashMap<&'a str, Vec<Option<Receiver>>>,
    out: ExtractedReferences,
}

impl<'a> Scanner<'a> {
    fn at(&self, k: usize) -> &'a str {
        if k < self.end {
            self.tokens[k].text
        } else {
            ""
        }
    }

    fn peek(&self) -> &'a str {
        self.at(self.pos)
    }

    fn eat(&mut self, text: &str) -> bool {
        let found = self.peek() == text;
        self.pos += usize::from(found);
        found
    }

    fn top(&mut self) -> &mut Frame<'a> {
        if self.frames.is_empty() {
            self.frames.push(Frame::default());
        }
        let last = self.frames.len() - 1;
        &mut self.frames[last]
    }

    fn reset(&mut self) {
        self.cur = None;
        self.ended = false;
        self.top().mixed = false;
    }

    fn value(&mut self, value: Option<Receiver>) {
        self.cur = value;
        self.ended = true;
    }

    fn taint(&mut self) {
        self.top().mixed = true;
        self.cur = None;
        self.ended = false;
    }

    /// The value of the whole expression that has just ended.
    fn result(&mut self) -> Option<Receiver> {
        let mixed = self.top().mixed;
        self.cur.clone().filter(|_| !mixed)
    }

    fn bind(&mut self, name: &'a str, value: Option<Receiver>, temp: bool) {
        self.locals.entry(name).or_default().push(value);
        let frame = self.top();
        if temp {
            frame.temp.push(name);
        } else {
            frame.bound.push(name);
        }
    }

    fn unbind(&mut self, names: Vec<&'a str>) {
        for name in names {
            if let Some(stack) = self.locals.get_mut(name) {
                stack.pop();
                if stack.is_empty() {
                    self.locals.remove(name);
                }
            }
        }
    }

    fn bind_pattern(&mut self, pattern: Pattern<'a>, value: Option<Receiver>, temp: bool) {
        let value = pattern.step.and_then(|s| match s {
            Some(s) => step(value, s),
            None => value,
        });
        for name in pattern.names {
            self.bind(name, value.clone(), temp);
        }
    }

    /// Consumes a balanced group that starts at the current bracket.
    fn skip_group(&mut self) {
        let mut depth = 0usize;
        while self.pos < self.end {
            match self.peek() {
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => depth = depth.saturating_sub(1),
                _ => {}
            }
            self.pos += 1;
            if depth == 0 {
                return;
            }
        }
    }

    fn skip_angles(&mut self) {
        self.pos += 1;
        self.until(&[]);
        self.eat(">");
    }

    /// Consumes `#[..]` / `#![..]` attributes and visibility.
    fn skip_attributes(&mut self) {
        loop {
            if self.eat("#") {
                self.eat("!");
            } else if !self.eat("pub") {
                return;
            }
            if matches!(self.peek(), "[" | "(") {
                self.skip_group();
            }
        }
    }

    /// Consumes tokens up to one of `stops`, `;` or a closing bracket outside all brackets.
    fn until(&mut self, stops: &[&str]) -> Span {
        let start = self.pos;
        // Which open brackets are `<`; only those does `>` close.
        let mut open = Vec::new();
        while self.pos < self.end {
            let t = self.peek();
            if open.is_empty() && (t == ";" || stops.contains(&t)) {
                break;
            }
            match t {
                "(" | "[" | "<" | "{" => open.push(t == "<"),
                ">" if open.last() == Some(&false) => {}
                ")" | "]" | ">" | "}" => {
                    while t != ">" && open.last() == Some(&true) {
                        open.pop();
                    }
                    if open.pop().is_none() {
                        break;
                    }
                }
                _ => {}
            }
            self.pos += 1;
        }
        (start, self.pos)
    }

    /// Consumes a pattern. Angle brackets do not occur outside turbofish here.
    fn pattern(&mut self, stops: &[&str]) -> Pattern<'a> {
        let (start, end) = self.until(stops);
        let words: Vec<&str> = (start..end)
            .map(|k| self.at(k))
            .filter(|t| !matches!(*t, "mut" | "ref" | "&" | "box"))
            .collect();
        match words[..] {
            [name] if is_lower(name) => Pattern {
                names: vec![name],
                step: Some(None),
            },
            ["Some" | "Ok", "(", name, ")"] if is_lower(name) => Pattern {
                names: vec![name],
                step: Some(Some(Step::Unwrap)),
            },
            _ => {
                let binds = |&k: &usize| {
                    is_lower(self.at(k)) && !matches!(self.at(k + 1), "::" | "(" | "{")
                        // In `S { a: z }` the field `a` is not bound.
                        && !(k + 1 < end && self.at(k + 1) == ":")
                };
                Pattern {
                    names: (start..end).filter(binds).map(|k| self.at(k)).collect(),
                    step: None,
                }
            }
        }
    }

    /// The pattern of a match arm, up to its guard or `=>`.
    fn arm(&mut self) {
        let top = self.top();
        top.waiting.clear();
        let mut old = std::mem::take(&mut top.temp);
        old.append(&mut top.chain);
        self.unbind(old);
        self.reset();
        let scrutinee = match &self.top().kind {
            Kind::Match(value) => value.clone(),
            _ => None,
        };
        let mut pattern = self.pattern(&["=>", "if"]);
        // Only `Some(x)` / `Ok(x)` take their type from the matched value.
        if pattern.step != Some(Some(Step::Unwrap)) {
            pattern.step = None;
        }
        self.bind_pattern(pattern, scrutinee, true);
    }

    /// The first part of `a + b` that names a type, without `&`, `mut`, `dyn` or `impl`.
    fn bound(&self, (start, end): Span) -> Option<Span> {
        let prefix = ["&", "mut", "*", "const", "dyn", "impl"];
        let marker = ["?", "Send", "Sync", "Clone", "Copy"];
        let mut depth = 0i32;
        let mut part = start;
        for k in start..=end {
            match if k < end { self.tokens[k].text } else { "+" } {
                "(" | "[" | "<" => depth += 1,
                ")" | "]" | ">" => depth -= 1,
                "+" if depth == 0 => {
                    while part < k && prefix.contains(&self.tokens[part].text) {
                        part += 1;
                    }
                    if part < k && !marker.contains(&self.tokens[part].text) {
                        return Some((part, k));
                    }
                    part = k + 1;
                }
                _ => {}
            }
        }
        None
    }

    /// A type as written, from the tokens of `span`; a generic parameter gives its bound.
    fn type_of(&self, span: Span) -> Option<String> {
        let (start, end) = self.bound(span)?;
        let first = self.tokens[start].text;
        let generic = self.own.get(first).or_else(|| self.outer.get(first));
        if let Some(bound) = generic {
            return bound.clone().filter(|_| end - start == 1);
        }
        self.written((start, end))
    }

    fn written(&self, (start, end): Span) -> Option<String> {
        let mut out = String::new();
        for k in start..end {
            let t = self.tokens[k].text;
            match t {
                "mut" | "dyn" | "impl" | "&" | "\"" => {}
                // The `+` before a dropped lifetime.
                "+" if matches!(self.at(k + 1), "" | ">" | ")" | ",") => {}
                "," if out.ends_with('<') => {}
                "," | ";" => out = out + t + " ",
                "=" | "+" | "->" => out = format!("{out} {t} "),
                "Self" => {
                    if self.tokens.get(k + 1).is_some_and(|n| n.text == "::") {
                        return None;
                    }
                    out += self.owner.as_deref()?;
                }
                _ => {
                    if t.starts_with(is_word) && out.ends_with(is_word) {
                        out.push(' ');
                    }
                    out += t;
                }
            }
            if out.len() > MAX_TYPE {
                return None;
            }
        }
        let out = out.trim().trim_end_matches("<>");
        (!out.is_empty()).then(|| plain(out))
    }

    /// Generic parameters `<..>` (`end` = `>`) or a `where` clause, into `own`.
    fn bounds(&mut self, end: &[&str]) {
        while self.pos < self.end && !end.contains(&self.peek()) {
            self.eat("const");
            let start = self.pos;
            let name = self.peek();
            self.pos += 1;
            let single = self.peek() == ":" || self.peek() == "," || self.peek() == ">";
            if !single {
                self.pos = start;
                self.until(&[",", "{"]);
            } else {
                let bound = self.eat(":").then(|| self.until(&[",", "=", "{"]));
                if is_ident(name) && (bound.is_some() || !self.outer.contains_key(name)) {
                    // The text is made here, once, however often the name is used.
                    let text = bound.and_then(|b| self.written(self.bound(b)?));
                    let known = self.own.entry(name).or_default();
                    *known = text.or(known.take());
                }
                self.until(&[",", "{"]);
            }
            if !self.eat(",") {
                return;
            }
        }
    }

    /// Parameters up to `close`, each with the tokens of its type.
    fn params(&mut self, close: &str) -> Vec<(Pattern<'a>, Option<Span>)> {
        let mut params = Vec::new();
        while self.pos < self.end && self.peek() != close {
            let before = self.pos;
            self.skip_attributes();
            let pattern = self.pattern(&[":", ",", close]);
            let ty = self.eat(":").then(|| self.until(&[",", close]));
            params.push((pattern, ty));
            self.eat(",");
            if self.pos == before {
                break;
            }
        }
        self.eat(close);
        params
    }

    /// The signature after `fn name`: parameters with their types, and the result type.
    fn signature(&mut self) -> (Vec<Let<'a>>, Option<String>) {
        self.own = HashMap::new();
        if self.eat("<") {
            self.bounds(&[">"]);
            self.eat(">");
        }
        let params = if self.eat("(") {
            self.params(")")
        } else {
            Vec::new()
        };
        let ret = self.eat("->").then(|| self.until(&["{", "where"]));
        if self.eat("where") {
            self.bounds(&["{", ";"]);
        }
        let bindings = params.into_iter().map(|(pattern, ty)| Let {
            pattern,
            known: Some(typed(ty.and_then(|t| self.type_of(t)))),
        });
        (bindings.collect(), ret.and_then(|r| self.type_of(r)))
    }

    /// `impl<..> .. where ..` of a container, into `outer`. Only `<` right after `impl` or the
    /// trait name declares parameters.
    fn container(&mut self) {
        self.own = HashMap::new();
        self.outer = HashMap::new();
        self.skip_attributes();
        while self.pos < self.end && !matches!(self.peek(), "impl" | "trait") {
            self.pos += 1;
        }
        if !self.eat("impl") {
            self.pos += 2;
        }
        if self.eat("<") {
            self.bounds(&[">"]);
            self.eat(">");
        }
        self.until(&["where", "{"]);
        if self.eat("where") {
            self.bounds(&["{", ";"]);
        }
        self.outer = std::mem::take(&mut self.own);
        // `impl<T: Go> Ext for T`: `Self` is what the bound says.
        if let Some(bound) = self.owner.as_deref().and_then(|o| self.outer.get(o)) {
            self.owner = bound.clone();
        }
    }

    fn fields(&mut self) {
        self.own = HashMap::new();
        self.outer = HashMap::new();
        self.skip_attributes();
        if !self.eat("struct") {
            return;
        }
        let owner = plain(self.peek());
        self.pos += 1;
        if self.eat("<") {
            self.bounds(&[">"]);
            self.eat(">");
        }
        if self.eat("where") {
            self.bounds(&["{", ";"]);
        }
        let tuple = self.peek() == "(";
        if !tuple && self.peek() != "{" {
            return;
        }
        self.pos += 1;
        let mut index = 0;
        while self.pos < self.end && !matches!(self.peek(), ")" | "}") {
            let before = self.pos;
            self.skip_attributes();
            let mut name = index.to_string();
            if !tuple {
                name = plain(self.peek());
                self.pos += 1;
                self.eat(":");
            }
            let ty = self.until(&[",", ")", "}"]);
            if let Some(ty) = self.type_of(ty) {
                self.out.types.push(TypeFact {
                    owner: Some(owner.clone()),
                    span: None,
                    name,
                    ty,
                });
            }
            self.eat(",");
            index += 1;
            if self.pos == before {
                return;
            }
        }
    }

    /// Scans a `fn`, `const` or `static` declaration.
    fn declaration(&mut self, kind: &str) {
        self.cur = None;
        self.ended = false;
        self.frames.clear();
        self.locals = HashMap::new();
        self.own = HashMap::new();
        self.skip_attributes();
        while self.pos < self.end && self.peek() != kind {
            self.pos += 1;
        }
        self.pos += 1;
        self.eat("mut");
        let name = plain(self.peek());
        self.pos += 1;
        let ty = if kind == "fn" {
            // Names of nested functions hide outer ones in the whole body.
            for k in self.pos..self.end {
                if self.at(k) == "fn" && is_ident(self.at(k + 1)) {
                    self.bind(self.at(k + 1), None, false);
                }
            }
            let (params, ret) = self.signature();
            for binding in params {
                self.bind_let(binding, None);
            }
            ret
        } else {
            let span = self.eat(":").then(|| self.until(&["="]));
            span.and_then(|s| self.type_of(s))
        };
        if let Some(ty) = ty {
            self.out.types.push(TypeFact {
                owner: None,
                span: Some(self.from),
                name,
                ty,
            });
        }
        if kind == "fn" && self.peek() != "{" {
            return;
        }
        // The body ends with its bracket, a value with its `;`; a line may hold more.
        let last = if kind == "fn" { "}" } else { ";" };
        while self.pos < self.end {
            let t = self.peek();
            self.token();
            if t == last && self.frames.len() <= 1 {
                return;
            }
        }
    }

    fn token(&mut self) {
        let t = self.peek();
        let previous = self.at(self.pos.wrapping_sub(1));
        self.pos += 1;
        match t {
            "{" => self.open_block(previous),
            "(" => {
                let kind = if self.ended {
                    Kind::Value(None)
                } else {
                    Kind::Group
                };
                self.open(kind);
            }
            "[" => {
                let indexed = if self.ended {
                    step(self.cur.take(), Step::Elem)
                } else {
                    None
                };
                self.open(Kind::Index(indexed));
            }
            ")" | "]" | "}" => self.close(),
            "." => self.member(),
            "?" => self.cur = step(self.cur.take(), Step::Unwrap),
            ";" => self.statement(),
            "," => {
                if matches!(self.top().kind, Kind::Match(_) | Kind::Matches) {
                    self.arm();
                } else {
                    // Closure parameters end here. A tuple or an argument list has no type.
                    let closure = std::mem::take(&mut self.top().temp);
                    self.unbind(closure);
                    let group = matches!(self.top().kind, Kind::Group);
                    self.reset();
                    self.top().mixed = group;
                }
            }
            "=>" => {
                self.reset();
                self.top().cond = false;
            }
            "=" if self.peek() != "=" => self.reset(),
            "#" => {
                self.eat("!");
                if self.peek() == "[" {
                    self.skip_group();
                }
            }
            "|" => self.pipe(),
            ".." => {
                if let Kind::Index(result) = &mut self.top().kind {
                    *result = None;
                }
                self.eat("=");
                self.taint();
            }
            // `&&` in a `let` chain: the link before it gets its value.
            "&" if self.peek() == "&" && !self.top().waiting.is_empty() => {
                self.pos += 1;
                self.link();
            }
            // Unary `&` and `*` keep the start of the expression.
            "&" | "*" if !self.ended => {}
            "::" => {
                if previous == ">" {
                    // `<T as Trait>::name`: which `name` is not known.
                    while is_ident(self.peek()) {
                        self.pos += 1;
                        if !self.eat("::") {
                            break;
                        }
                    }
                    self.value(None);
                }
            }
            _ if t.starts_with(|c: char| c == '"' || c.is_ascii_digit()) => self.value(None),
            _ if t.starts_with(is_word) => self.word(t, previous),
            _ => {
                // A two-character operator is consumed whole.
                self.eat("=");
                self.taint();
            }
        }
    }

    fn open(&mut self, kind: Kind) {
        self.frames.push(Frame {
            kind,
            ..Frame::default()
        });
        self.cur = None;
        self.ended = false;
    }

    fn open_block(&mut self, previous: &str) {
        // In a condition, a `{` with no expression before it is a block of the condition.
        if self.top().cond && !self.ended && previous != ".." {
            return self.open(Kind::Group);
        }
        let parent = self.top();
        let matching = parent.matching;
        let waiting = std::mem::take(&mut parent.waiting);
        let chain = std::mem::take(&mut parent.chain);
        parent.cond = false;
        parent.matching = false;
        let value = self.result();
        let kind = if matching {
            Kind::Match(value.clone())
        } else {
            Kind::Block
        };
        self.open(kind);
        let block = self.top();
        block.arm_body = previous == "=>";
        block.bound = chain;
        for binding in waiting {
            self.bind_let(binding, value.clone());
        }
        if matching {
            self.arm();
        }
    }

    fn bind_let(&mut self, binding: Let<'a>, value: Option<Receiver>) {
        let value = binding.known.unwrap_or(value);
        self.bind_pattern(binding.pattern, value, false);
    }

    fn link(&mut self) {
        let value = self.result();
        let mark = self.top().bound.len();
        for binding in std::mem::take(&mut self.top().waiting) {
            self.bind_let(binding, value.clone());
        }
        let top = self.top();
        let names = top.bound.split_off(mark);
        top.chain.extend(names);
        self.reset();
    }

    fn close(&mut self) {
        if self.frames.len() < 2 {
            return;
        }
        let value = self.result();
        let Some(frame) = self.frames.pop() else {
            return;
        };
        self.unbind(frame.temp);
        self.unbind(frame.bound);
        self.unbind(frame.chain);
        match frame.kind {
            Kind::Group => self.value(value),
            Kind::Value(result) | Kind::Method(_, result) | Kind::Index(result) => {
                self.value(result)
            }
            Kind::Matches => self.value(None),
            Kind::Impl(owner) => {
                self.owner = owner;
                self.cur = None;
                self.ended = false;
            }
            Kind::Block | Kind::Match(_) => {
                self.cur = None;
                self.ended = false;
                let next_arm = frame.arm_body && !matches!(self.peek(), "." | "?" | "}");
                if next_arm && matches!(self.top().kind, Kind::Match(_)) {
                    self.eat(",");
                    self.arm();
                }
            }
        }
    }

    /// `;`: ends the statement and binds its `let`.
    fn statement(&mut self) {
        let value = self.result();
        let old = std::mem::take(&mut self.top().temp);
        self.unbind(old);
        if let Some(binding) = self.top().pending.take() {
            self.bind_let(binding, value);
        }
        let top = self.top();
        top.waiting.clear();
        top.cond = false;
        let chain = std::mem::take(&mut top.chain);
        self.unbind(chain);
        self.reset();
    }

    /// `.name`, `.name(..)`, `.0`.
    fn member(&mut self) {
        let name = self.peek();
        if !name.starts_with(is_word) {
            return;
        }
        self.pos += 1;
        if name == "await" {
            return;
        }
        if self.peek() == "::" && self.at(self.pos + 1) == "<" {
            self.pos += 1;
            self.skip_angles();
        }
        let recv = self.cur.take();
        if self.peek() == "(" {
            self.emit(name, RefTarget::Method(recv.clone()), EdgeKind::Calls);
            self.pos += 1;
            let result = step(recv.clone(), Step::Method(plain(name)));
            self.open(Kind::Method(recv, result));
        } else {
            self.value(step(recv, Step::Field(plain(name))));
        }
    }

    fn emit(&mut self, name: &str, target: RefTarget, kind: EdgeKind) {
        let line = self.tokens[self.pos - 1].line;
        self.out.refs.push(UnresolvedRef {
            from: self.from,
            name: plain(name),
            target,
            kind,
            line,
        });
    }

    fn emit_path(&mut self, path: &[&str], kind: EdgeKind) {
        if let Some((name, qualifier)) = path.split_last() {
            let qualifier = qualifier.iter().map(|s| plain(s)).collect();
            self.emit(name, RefTarget::Path(qualifier), kind);
        }
    }

    /// `|params|` of a closure, or the operator.
    fn pipe(&mut self) {
        if self.ended {
            if !self.eat("|") {
                self.eat("=");
            }
            self.taint();
            return;
        }
        // The closure itself is not the value its body ends with.
        self.top().mixed = true;
        if self.eat("|") {
            return;
        }
        let element = match &self.top().kind {
            Kind::Method(recv, _) => step(recv.clone(), Step::Elem),
            _ => None,
        };
        let params = self.params("|");
        let alone = params.len() == 1;
        for (pattern, ty) in params {
            let value = match ty {
                Some(ty) => typed(self.type_of(ty)),
                None if alone => element.clone(),
                None => None,
            };
            self.bind_pattern(pattern, value, true);
        }
        if self.eat("->") {
            self.until(&["{"]);
        }
    }

    /// A keyword or the first segment of a path.
    fn word(&mut self, t: &'a str, previous: &str) {
        match t {
            "let" => {
                let pattern = self.pattern(&["=", ":"]);
                let ty = self.eat(":").then(|| self.until(&["="]));
                let known = ty.map(|t| typed(self.type_of(t)));
                self.eat("=");
                self.reset();
                let binding = Let { pattern, known };
                let top = self.top();
                if top.cond {
                    top.waiting.push(binding);
                } else {
                    top.pending = Some(binding);
                }
            }
            "if" | "while" | "match" => {
                // Nested in a condition, it has blocks of its own: waiting names are unknown.
                for binding in std::mem::take(&mut self.top().waiting) {
                    self.bind_pattern(binding.pattern, None, true);
                }
                self.reset();
                let top = self.top();
                top.cond = true;
                top.matching = t == "match";
            }
            "for" if self.peek() != "<" => {
                let mut pattern = self.pattern(&["in"]);
                if self.eat("in") {
                    pattern.step = pattern.step.map(|_| Some(Step::Elem));
                    self.reset();
                    let top = self.top();
                    top.cond = true;
                    let known = None;
                    top.waiting.push(Let { pattern, known });
                }
            }
            // The `else` of a `let .. else` does not follow a `}`, that of an `if` does. Its
            // block does not see the names, which are bound at `;`.
            "else" => {
                if previous != "}" {
                    let value = self.result();
                    if let Some(binding) = &mut self.top().pending {
                        binding.known.get_or_insert(value);
                    }
                }
                self.reset();
            }
            "return" | "break" | "in" => self.reset(),
            "true" | "false" => self.value(None),
            "as" => {
                while matches!(self.peek(), "&" | "*" | "const" | "mut" | "dyn") {
                    self.pos += 1;
                }
                let start = self.pos;
                while is_ident(self.peek()) || self.peek() == "::" {
                    self.pos += 1;
                }
                if self.peek() == "<" && self.at(self.pos + 1) != "=" {
                    self.skip_angles();
                }
                let ty = self.type_of((start, self.pos));
                self.value(typed(ty));
            }
            // Local items that declare no values.
            "use" | "struct" | "enum" | "type" if t == "use" || is_ident(self.peek()) => {
                if self.peek() != "<" {
                    self.until(&["{"]);
                    if self.peek() == "{" {
                        self.skip_group();
                    }
                }
            }
            // `Self` in a local `impl` or `trait` is not the outer one.
            "impl" | "trait" => {
                self.until(&["{"]);
                if self.eat("{") {
                    let owner = self.owner.take();
                    self.open(Kind::Impl(owner));
                }
            }
            "fn" if is_ident(self.peek()) => {
                self.pos += 1;
                let outer_generics = std::mem::take(&mut self.own);
                let (params, _) = self.signature();
                self.own = outer_generics;
                self.top().waiting.extend(params);
                self.reset();
            }
            "const" | "static" if is_ident(self.peek()) && self.at(self.pos + 1) == ":" => {
                self.pos += 2;
                self.until(&["="]);
            }
            "macro_rules" if self.eat("!") => {
                self.pos += 1;
                self.skip_group();
            }
            // Keywords and `_` keep the state.
            _ if KEYWORDS.contains(&t) || t == "_" => {}
            _ => self.path(t, previous),
        }
    }

    /// `a::b::c` and what follows it.
    fn path(&mut self, first: &'a str, previous: &str) {
        let mut path = vec![first];
        while self.peek() == "::" {
            let next = self.at(self.pos + 1);
            if next == "<" {
                self.pos += 1;
                self.skip_angles();
            } else if is_ident(next) {
                self.pos += 2;
                path.push(next);
            } else {
                break;
            }
        }
        let owner = self.owner.clone();
        if first == "Self" {
            match &owner {
                Some(owner) => path[0] = owner,
                None => path.clear(),
            }
        }
        let Some(&name) = path.last().filter(|_| path.len() <= MAX_PATH) else {
            return self.value(None);
        };
        let single = path.len() == 1;
        let local = self.locals.get(name).and_then(|s| s.last()).cloned();
        let local = local.filter(|_| single);
        let upper = name.starts_with(char::is_uppercase);
        let type_path = || typed(Some(plain(&path.join("::"))).filter(|p| p.len() <= MAX_TYPE));
        match self.peek() {
            "(" => {
                let kind = if matches!(name, "Some" | "Ok" | "Err") {
                    Kind::Value(None)
                } else if upper {
                    Kind::Value(type_path())
                } else if local.is_some() || name == "self" {
                    Kind::Value(None)
                } else {
                    self.emit_path(&path, EdgeKind::Calls);
                    Kind::Value(item(path))
                };
                self.pos += 1;
                self.open(kind);
            }
            "!" if self.at(self.pos + 1) != "=" => {
                self.pos += 1;
                if matches!(self.peek(), "(" | "[" | "{") {
                    self.pos += 1;
                    let matches = name == "matches";
                    self.open(if matches {
                        Kind::Matches
                    } else {
                        Kind::Value(None)
                    });
                }
            }
            "{" if upper && !self.top().cond => {
                self.pos += 1;
                self.open(Kind::Value(type_path()));
            }
            next => {
                if name == "self" && single {
                    self.value(typed(owner.clone()));
                } else if let Some(value) = local {
                    self.value(value);
                } else if is_screaming(name) {
                    self.value(item(path));
                } else if upper && name.contains(char::is_lowercase) && name != "None" {
                    // A unit struct.
                    self.value(type_path());
                } else {
                    let stands = matches!(previous, "(" | "," | "&" | "=" | ":" | "=>" | "return")
                        && matches!(next, ")" | "," | ";" | "}" | "]");
                    if is_lower(name) && (!single || stands) {
                        self.emit_path(&path, EdgeKind::References);
                    }
                    self.value(None);
                }
            }
        }
    }

    /// Every `use` item; the prefixes of nested groups are on an explicit stack.
    fn imports(&mut self) {
        while self.pos < self.end {
            self.pos += 1;
            if self.at(self.pos - 1) != "use" || self.peek() == "<" {
                continue;
            }
            let mut prefix: Vec<&str> = Vec::new();
            let mut groups = Vec::new();
            while self.pos < self.end && !self.eat(";") {
                let t = self.peek();
                self.pos += 1;
                match t {
                    "{" => groups.push(prefix.len()),
                    "}" | "," => {
                        if t == "}" {
                            groups.pop();
                        }
                        prefix.truncate(groups.last().copied().unwrap_or(0));
                    }
                    "*" => self.import(&prefix, "*", None),
                    _ if t.starts_with(is_word) => {
                        if self.eat("::") {
                            if prefix.len() < MAX_PATH {
                                prefix.push(t);
                            }
                            continue;
                        }
                        let alias = self.eat("as").then(|| plain(self.peek()));
                        self.pos += usize::from(alias.is_some());
                        match prefix.split_last() {
                            Some((last, path)) if t == "self" => self.import(path, last, alias),
                            _ => self.import(&prefix, t, alias),
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn import(&mut self, path: &[&str], name: &str, alias: Option<String>) {
        self.out.imports.push(RawImport {
            path: path.iter().map(|s| plain(s)).collect(),
            name: plain(name),
            alias,
        });
    }
}

/// References of `source`, whose declarations are `spans` in line order.
pub(super) fn extract(source: &str, spans: &[SymbolSpan]) -> ExtractedReferences {
    let lines = lines(source);
    let tokens = tokenize(&lines);
    let end = tokens.len();
    let mut scanner = Scanner {
        tokens,
        pos: 0,
        end,
        from: 0,
        owner: None,
        outer: HashMap::new(),
        own: HashMap::new(),
        cur: None,
        ended: false,
        frames: Vec::new(),
        locals: HashMap::new(),
        out: ExtractedReferences::default(),
    };
    scanner.imports();
    // The last line of the enclosing `impl` / `trait`.
    let mut container_end = 0;
    for (from, span) in spans.iter().enumerate() {
        if span.line_start > container_end {
            scanner.owner = None;
            scanner.outer = HashMap::new();
        }
        scanner.pos = scanner.tokens.partition_point(|t| t.line < span.line_start);
        scanner.end = scanner.tokens.partition_point(|t| t.line <= span.line_end);
        scanner.from = from;
        match span.kind {
            "impl" | "trait" => {
                container_end = span.line_end;
                let signature = plain(&span.signature);
                let name = symbol_name(&SymbolSpan {
                    signature,
                    ..span.clone()
                });
                scanner.owner = Some(name).filter(|n| !n.is_empty());
                scanner.container();
            }
            "struct" => {
                let outer = std::mem::take(&mut scanner.outer);
                scanner.fields();
                scanner.outer = outer;
            }
            "fn" | "const" | "static" => scanner.declaration(span.kind),
            _ => {}
        }
    }
    scanner.out
}

#[cfg(test)]
mod tests {
    use super::super::{LanguageAdapter, RustAdapter};
    use super::*;
    use std::time::{Duration, Instant};

    fn run(source: &str) -> ExtractedReferences {
        let spans = RustAdapter.extract_symbol_spans(source, "rs");
        RustAdapter
            .extract_references(source, "rs", &spans)
            .expect("Rust has references")
    }

    fn show_receiver(r: &Receiver) -> String {
        let mut out = match &r.root {
            Root::Type(t) => t.clone(),
            Root::Item(path) => format!("{}()", path.join("::")),
        };
        for step in &r.steps {
            match step {
                Step::Field(n) => out += &format!(".{n}"),
                Step::Method(n) => out += &format!(".{n}()"),
                Step::Unwrap => out += "?",
                Step::Elem => out += "[]",
            }
        }
        out
    }

    /// `a::f` is a call, `&a::f` a value use, `Type|m` a method call, `_` an unknown receiver.
    fn show(r: &UnresolvedRef) -> String {
        match &r.target {
            RefTarget::Path(path) => {
                let amp = if r.kind == EdgeKind::References {
                    "&"
                } else {
                    ""
                };
                let mut segments = path.clone();
                segments.push(r.name.clone());
                format!("{amp}{}", segments.join("::"))
            }
            RefTarget::Method(recv) => {
                let recv = recv.as_ref().map_or("_".to_string(), show_receiver);
                format!("{recv}|{}", r.name)
            }
        }
    }

    fn check(table: &[(&str, &[&str])]) {
        for (source, want) in table {
            let got: Vec<String> = run(source).refs.iter().map(show).collect();
            assert_eq!(got, *want, "{source}");
        }
    }

    #[test]
    fn paths_and_calls() {
        check(&[
            ("fn f() { g(); a::b::h(1); }", &["g", "a::b::h"]),
            (
                "fn f(s: S) { parse::<u8>(s); Vec::<u8>::new(); }",
                &["parse", "Vec::new"],
            ),
            (
                "struct S;\nimpl S {\n fn f(&self) { Self::g(); self.h(); }\n}",
                &["S::g", "S|h"],
            ),
            (
                "trait T {\n fn f(&self) { Self::g(); self.h() }\n}",
                &["T::g", "T|h"],
            ),
            (
                "fn f() { <S as T>::make(); ::std::mem::drop(1) }",
                &["std::mem::drop"],
            ),
            (
                "fn f() { make().run(); a::make().x.run() }",
                &["make", "make()|run", "a::make", "a::make().x|run"],
            ),
            (
                "const N: u8 = make(LIMIT);\nstatic M: u8 = a::make();",
                &["make", "a::make"],
            ),
            ("fn f() { LIMIT.max(1) }", &["LIMIT()|max"]),
        ]);
    }

    #[test]
    fn constructors_macros_and_struct_literals() {
        check(&[
            (
                "fn f() { Foo(1).a(); Some(x()).b(); Ok(S::new()).c(); Err(e()).d() }",
                &["Foo|a", "x", "_|b", "S::new", "_|c", "e", "_|d"],
            ),
            (
                "fn f() { assert_eq!(a(), b.c()); vec![d()]; m! { e() } }",
                &["a", "_|c", "d", "e"],
            ),
            ("fn f(b: B) { Foo { a: g(), b }.run() }", &["g", "Foo|run"]),
            (
                "fn f() { if a == Kind::A { g() } while x < MAX { h() } }",
                &["g", "h"],
            ),
            ("fn f() { macro_rules! m { () => { g() } } h() }", &["h"]),
            (
                "fn f(a: A) { matches!(a, A::B(x) | A::C { y, z } if ok(y)); }",
                &["ok"],
            ),
        ]);
    }

    #[test]
    fn values() {
        check(&[
            (
                "fn f() { v.map(Foo::new); v.map(parse); let h = util::hash; run(&handler, x) }",
                &[
                    "_|map",
                    "&Foo::new",
                    "_|map",
                    "&parse",
                    "&util::hash",
                    "run",
                    "&handler",
                    "&x",
                ],
            ),
            ("fn f(x: u8) -> u8 { let y = x; g(x, y); y }", &["g"]),
            ("fn f() -> S { S { run: go } }", &["&go"]),
            ("fn f() { a.b = c + d; if e { } }", &[]),
        ]);
    }

    #[test]
    fn methods_fields_and_operators() {
        check(&[
            (
                "fn f(a: &A) { a.x.0.run(); a.get().await.run(); a.load()?.run(); a.get::<u8>().run() }",
                &["A.x.0|run", "A|get", "A.get()|run", "A|load", "A.load()?|run", "A|get", "A.get()|run"],
            ),
            ("fn f(a: A, v: Vec<B>) { (&mut *a).run(); v[0].run(); v[1..].run() }", &["A|run", "Vec<B>[]|run", "_|run"]),
            ("fn f(a: A) { (a as B).run(); (a + 1).run(); (!a).run(); (a, 1).run() }", &["B|run", "_|run", "_|run", "_|run"]),
            ("fn f(a: A, b: B) { let c = a == b; c.run(); let d = a < b; d.run() }", &["_|run", "_|run"]),
            ("fn f() { \"x\".len(); 1.max(2) }", &["_|len", "_|max"]),
        ]);
    }

    #[test]
    fn lets_and_patterns() {
        check(&[
            (
                "fn f() { let a = A::new(); a.run(); let mut b: B<C> = x(); b.run(); let c; c.run() }",
                &["A::new", "A::new()|run", "x", "B<C>|run", "_|run"],
            ),
            (
                "fn f(o: Option<A>) { let Some(x) = o else { return }; x.run(); if let Ok(y) = o { y.run() } y.run() }",
                &["Option<A>?|run", "Option<A>?|run", "_|run"],
            ),
            (
                "fn f(o: O) { while let Some(x) = o.next() { x.run() } for y in o.all() { y.run() } }",
                &["O|next", "O.next()?|run", "O|all", "O.all()[]|run"],
            ),
            (
                "fn f(a: A) { let (a, b) = pair(); a.run(); b.run() }",
                &["pair", "_|run", "_|run"],
            ),
            (
                "fn f(r: R) { match r.get() { Ok(x) if x.ok() => x.run(), Err(E { code, .. }) => { code.run() } x => x.run(), } }",
                &["R|get", "R.get()?|ok", "R.get()?|run", "_|run", "_|run"],
            ),
            ("fn f(a: A) { let x = if c { a } else { b }; x.run() }", &["_|run"]),
            // A `let` waits for its `;`, past the blocks of its value.
            (
                "fn f() { let a = if c { x } else { y }; let b = match d { _ => 0 }; g(a, b) }",
                &["g"],
            ),
            (
                "fn f() { let n: u8; type T<'a> = [(&'a str, &'a str)]; struct L { a: [u8; N] } g(n) }",
                &["g"],
            ),
            // Shadowing ends with its block.
            (
                "fn f(a: A) { { let a = B::new(); a.run() } a.run() }",
                &["B::new", "B::new()|run", "A|run"],
            ),
        ]);
    }

    #[test]
    fn closures() {
        check(&[
            (
                "fn f(v: V) { v.iter().for_each(|x| x.run()); v.map(|x: &X| x.run()); v.fold(|&a, b| b.run()) }",
                &["V|iter", "V.iter()|for_each", "V.iter()[]|run", "V|map", "X|run", "V|fold", "_|run"],
            ),
            ("fn f(x: A) { let g = |x: B| x.run(); x.run(); g() }", &["B|run", "A|run"]),
            ("fn f(x: A) { let y = || x.run(); y.run() }", &["A|run", "_|run"]),
            ("fn f(a: bool) { a || check(); let parse = |s| s; parse(1) }", &["check"]),
            ("fn f() { run(move |x| { x.go() }) }", &["run", "_|go"]),
        ]);
    }

    #[test]
    fn nested_fns_and_attributes() {
        check(&[
            (
                "fn f() { helper(); fn helper(a: A) { a.run(); g() } }",
                &["A|run", "g"],
            ),
            (
                "#[doc = x()]\nfn f() {\n #[cfg(all(a, b))]\n g();\n}",
                &["g"],
            ),
        ]);
    }

    #[test]
    fn parameter_types() {
        check(&[
            (
                "fn f<T: Run + Send>(a: T, b: &'a mut dyn Go, c: impl Send + Fly) { a.x(); b.y(); c.z() }",
                &["Run|x", "Go|y", "Fly|z"],
            ),
            ("fn f<T, U>(a: T, b: U) where U: ?Sized + Go<u8> { a.x(); b.y() }", &["_|x", "Go<u8>|y"]),
            (
                "struct S<T>(T);\nimpl<T: Run> S<T> {\n fn f(&self, t: T, o: &Self) { t.a(); o.b() }\n}",
                &["Run|a", "S|b"],
            ),
            ("fn f((a, b): (A, B), x: Cow<'_, str>) { a.run(); x.run() }", &["_|run", "Cow<str>|run"]),
        ]);
    }

    #[test]
    fn let_chains_closures_and_let_else() {
        check(&[
            (
                "fn f(a: A, b: B) { if let Some(x) = a.get() && let Some(y) = b.other() { x.run() } x.run() }",
                &["A|get", "B|other", "A.get()?|run", "_|run"],
            ),
            (
                "fn f(x: X) { g(|x: Y| x.go(), x.run()) }",
                &["g", "Y|go", "X|run"],
            ),
            ("fn f(a: A, b: B) { let r = a..=b; r.run() }", &["_|run"]),
            (
                "fn f(x: X, o: O) { let Some(x) = o.get() else { x.bad(); return }; x.run() }",
                &["O|get", "X|bad", "O.get()?|run"],
            ),
        ]);
    }

    #[test]
    fn blocks_in_conditions_and_bodies() {
        check(&[
            (
                "fn f(p: P) { if let Some(x) = unsafe { p.get() } { x.run() } }",
                &["P|get", "P.get()?|run"],
            ),
            (
                "fn f(p: P) { match unsafe { p.get() } { Some(y) => g(y) } }",
                &["P|get", "g"],
            ),
            (
                "fn f(a: A, x: X) { if { a.ok() } { h() } match (x) { _ => i() } if s == \"a\" { j() } for _ in 0.. { k() } }",
                &["A|ok", "h", "i", "j", "k"],
            ),
            (
                "fn f(ps: P) { for Point { x, y } in ps.all() { g(x, y) } if let P { x } = ps { g(x) } }",
                &["P|all", "g", "g"],
            ),
            (
                "struct S;\nimpl S {\n fn f(&self) { impl X for Y { fn h(&self) { self.a(); Self::b() } } self.c() }\n}",
                &["_|a", "S|c"],
            ),
            (
                "fn f(a: A) { let v = parse::<[u8; 4]>(a); h(v) }",
                &["parse", "h"],
            ),
            ("fn a() {} fn b() { c() }", &[]),
            (
                "fn f(a: A) { if a.b == true { g() } match false { Some(v) => h(), _ => {} } }",
                &["g", "h"],
            ),
            (
                "fn f(o: O) { if o.x() != false { let y = o.y(); } else if let Some(z) = true.then(|| o) { z.run() } }",
                &["O|x", "O|y", "_|then", "_|run"],
            ),
            (
                "fn f(o: O) { if let Some(x) = o.a() == false { x.run() } }",
                &["O|a", "_|run"],
            ),
            ("const A: u8 = if x() { y() } else { z() }; fn b() { c() }", &["x", "y", "z"]),
        ]);
    }

    #[test]
    fn literals_patterns_and_values() {
        check(&[
            (
                "fn f() { run(b\"x\"); run(c\"x\"); run(br\"x\"); run(b'x'); b\"x\".len() }",
                &["run", "run", "run", "run", "_|len"],
            ),
            (
                "fn f(s: S, a: A) { let S { a: z } = s; g(z); a.run() }",
                &["g", "A|run"],
            ),
            ("fn f(r#type: T) { r#type.run() }", &["T|run"]),
            (
                "fn f(a: A) { Some(a).take(); Ok(a).map(g) }",
                &["_|take", "_|map", "&g"],
            ),
            (
                "fn f() { RustAdapter.extract(); let s = Unit; s.go(); None.is_some() }",
                &["RustAdapter|extract", "Unit|go", "_|is_some"],
            ),
        ]);
    }

    #[test]
    fn generics_of_containers() {
        check(&[
            (
                "struct Bar;\nimpl From<Foo> for Bar {\n fn from(foo: Foo) -> Self { foo.run() }\n}",
                &["Foo|run"],
            ),
            (
                "impl Wrap<Foo> {\n fn f(foo: Foo) { foo.run() }\n}",
                &["Foo|run"],
            ),
            (
                "trait Conv: Into<Foo> {\n fn f(foo: Foo) { foo.run() }\n}",
                &["Foo|run"],
            ),
            (
                "impl<T: Go> Ext for T {\n fn f(&self) { self.run() }\n}",
                &["Go|run"],
            ),
            (
                "fn f(a: Box<Fn(u8) -> Bar + 'static>) { a.run() }",
                &["Box<Fn(u8) -> Bar>|run"],
            ),
        ]);
    }

    #[test]
    fn second_review() {
        check(&[
            (
                "fn f(x: X, a: A) { match a { P if let Some(x) = a.b() && a.ok() => 1, _ => 2 }; x.end() }",
                &["A|b", "A|ok", "X|end"],
            ),
            (
                "fn f(a: A, n: u8) { while n as usize <= a.len() { a.step(); g(n) } a.end() }",
                &["A|len", "A|step", "g", "A|end"],
            ),
            (
                "fn f(i: I, a: A) { if i.c() { i.parse::<Token![>]>()?; a.b() } else { a.d() } g() }",
                &["I|c", "I|parse", "A|b", "A|d", "g"],
            ),
            (
                "fn f(a: A, b: B) { if let Some(x) = if a.c() { a.k() } else { b.k() } { x.run() } }",
                &["A|c", "A|k", "B|k", "_|run"],
            ),
            (
                "fn f(t: r#dyn::T) { t.r#type(); t.r#in.r#as(); r#match::r#fn(); g(r#mod::r#as) }",
                &["dyn::T|type", "dyn::T.in|as", "match::fn", "g", "&mod::as"],
            ),
        ]);
        let got = run("use r#a::r#type as r#fn;\nstruct r#struct { r#in: r#mod::X }\nfn r#move() -> r#mod::Y {}\n");
        let import = &got.imports[0];
        assert_eq!(
            (import.path.join("::"), &*import.name),
            ("a".into(), "type")
        );
        assert_eq!(import.alias.as_deref(), Some("fn"));
        let facts: Vec<String> = got
            .types
            .iter()
            .map(|t| format!("{:?} {} {}", t.owner, t.name, t.ty))
            .collect();
        assert_eq!(facts, ["Some(\"struct\") in mod::X", "None move mod::Y"]);
    }

    #[test]
    fn declared_types() {
        let source = "pub struct S<'a, T> {\n    #[serde(default)]\n    pub(crate) a: &'a [Foo],\n    b: HashMap<String, Vec<u8>>,\n    c: T,\n}\nstruct P(pub A, B);\nimpl S<'_, u8> {\n    fn make() -> Result<Self, E> { x() }\n    fn item(&self) -> Self::Out { x() }\n}\nconst N: usize = 1;\nstatic mut M: &str = \"\";\n";
        let got: Vec<String> = run(source)
            .types
            .iter()
            .map(|t| {
                let owner = t.owner.as_deref().unwrap_or("-");
                format!("{owner} {:?} {} {}", t.span, t.name, t.ty)
            })
            .collect();
        let want = [
            "S None a [Foo]",
            "S None b HashMap<String, Vec<u8>>",
            "P None 0 A",
            "P None 1 B",
            "- Some(3) make Result<S, E>",
            "- Some(5) N usize",
            "- Some(6) M str",
        ];
        assert_eq!(got, want);
    }

    #[test]
    fn imports() {
        let source = "use a::b;\npub use crate::c::{self, d as e, f::{g, *}};\nfn f() { use h::i; }\nuse ::j as k;\n";
        let got: Vec<String> = run(source)
            .imports
            .iter()
            .map(|i| format!("{} {} {:?}", i.path.join("::"), i.name, i.alias))
            .collect();
        let want = [
            "a b None",
            "crate c None",
            "crate::c d Some(\"e\")",
            "crate::c::f g None",
            "crate::c::f * None",
            "h i None",
            " j Some(\"k\")",
        ];
        assert_eq!(got, want);
    }

    #[test]
    fn strings_comments_and_lines() {
        check(&[(
            "fn f() { \"g()\"; // h()\n /* i() */ r#\"j()\"#; '('; }",
            &[],
        )]);
        let got = run("fn a() {}\nfn b() {\n    a();\n}\n");
        assert_eq!((got.refs[0].from, got.refs[0].line), (1, 3));
    }

    #[test]
    fn broken_source_does_not_panic() {
        let whole = "use a::{b, c};\nstruct S<T: A> { x: T }\nimpl S<u8> {\n fn f<'a>(&'a self, v: &[u8]) -> u8 where u8: A { let Some(x) = v.get(0) else { panic!(\"\") }; match x { 1 if true => g(|y| y.0.h::<u8>()), _ => r#type::<S>(), } }\n}\n";
        for end in 0..=whole.len() {
            run(&whole[..end]);
            run(&whole[end..]);
        }
        for source in [
            "fn f() { )]} g() }",
            "fn f( { ([{",
            "use a::{{{",
            "struct S {",
            "impl",
            "fn",
        ] {
            run(source);
        }
    }

    #[test]
    fn long_inputs_stay_linear() {
        type Build = fn(usize) -> String;
        let body = |text: String| format!("fn f() {{\n{text}\n}}\n");
        let table: [(&str, Build); 16] = [
            ("bounds", |n| {
                let (bound, params) = ("Send + ".repeat(n), "a: T, ".repeat(n));
                format!("}}\nfn g<T: {bound}X>({params}) {{")
            }),
            ("impl bounds", |n| {
                let (bound, one) = ("Send + ".repeat(n), "fn h(a: T) {}\n");
                format!(
                    "}}\nimpl<T: {bound}X> S<T> {{\n{}}}\nfn i() {{",
                    one.repeat(n / 10)
                )
            }),
            ("field bounds", |n| {
                let (bound, fields) = ("Send + ".repeat(n), "a: T,\n".repeat(n));
                format!("}}\nstruct S<T: {bound}X> {{\n{fields}}}\nfn i() {{")
            }),
            ("closure nest", |n| {
                format!("{}x{}", "v.map(|a| a.b(\n".repeat(n), "))".repeat(n))
            }),
            ("match arms", |n| {
                format!("match x {{\n{}}}", "Some(a) => a.b(),\nc => {}\n".repeat(n))
            }),
            ("nested functions", |n| "fn h(a: A) { a.b() }\n".repeat(n)),
            ("uses", |n| format!("use a::{{{}}};", "b,\n".repeat(n))),
            ("calls", |n| "g(a);\n".repeat(n)),
            ("chain", |n| format!("a(){}", "\n.b()".repeat(n))),
            ("lets", |n| "let x = x.y;\nx.z();\n".repeat(n)),
            ("parens", |n| {
                format!("{}x{}", "g(\n".repeat(n), ")".repeat(n))
            }),
            ("blocks", |n| {
                format!("{}{}", "{ let a = 1;\n".repeat(n), "}".repeat(n))
            }),
            ("closures", |n| "v.map(|x| x.a());\n".repeat(n)),
            ("paths", |n| {
                format!("let p = a{};\n{}", "::a".repeat(n), "p.run();\n".repeat(n))
            }),
            ("keywords", |n| "for x\nmatches!(\nif let\n".repeat(n)),
            ("generics", |n| {
                format!("let p: {}u8;\n{}", "A<".repeat(n), "p.run();\n".repeat(n))
            }),
        ];
        let time = |source: &str| {
            let spans = RustAdapter.extract_symbol_spans(source, "rs");
            let best = (0..3).map(|_| {
                let start = Instant::now();
                RustAdapter.extract_references(source, "rs", &spans);
                start.elapsed()
            });
            best.min().unwrap_or_default()
        };
        let mut inputs: Vec<(&str, String, String)> = table
            .iter()
            .map(|(name, build)| (*name, body(build(5_000)), body(build(20_000))))
            .collect();
        let functions = |n: usize| "fn same() { same() }\n".repeat(n);
        inputs.push(("functions", functions(5_000), functions(20_000)));
        for (name, small, large) in inputs {
            let (a, b) = (time(&small), time(&large));
            let limit = a.max(Duration::from_millis(5)) * 8;
            assert!(b < limit, "{name}: {a:?} -> {b:?}");
        }
    }
}
