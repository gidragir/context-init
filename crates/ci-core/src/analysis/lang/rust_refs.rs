//! Imports, references and declared types of a Rust file, for the symbol graph: one forward
//! scan over the tokens of each function and constant, with an explicit stack of brackets.
//! A wrong receiver type would make a false edge, so what is uncertain stays unknown.

use std::collections::{HashMap, HashSet};

use super::text::{blank_comments, mask_code, symbol_name, Flavor};
use super::SymbolSpan;
use crate::analysis::graph::{
    ExtractedReferences, RawImport, Receiver, RefTarget, Root, Step, TypeFact, UnresolvedRef,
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
/// unless `x` is a keyword. `unsafe` is dropped: its block is a block like any.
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
            if c != '\'' && !prefix && !again && &rest[..len] != "unsafe" {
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
    Block,
    /// The body of a `match`, or `matches!(..)`: after a `,` comes a pattern.
    Match,
    /// `v[..]`: an element of `v`, or unknown when the index is a range.
    Index(Option<Receiver>),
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
    /// After `if`, `while`, `match`, `for`: the next `{` opens a block, not a struct literal,
    /// where the names of `temp` from this number on end.
    cond: Option<usize>,
    matching: bool,
    /// An operator made the type of the whole expression unknown.
    mixed: bool,
    arm_body: bool,
}

#[derive(Default)]
struct Scanner<'a> {
    tokens: Vec<Token<'a>>,
    pos: usize,
    end: usize,
    from: usize,
    /// The type of the enclosing `impl` / `trait`.
    owner: Option<String>,
    /// Names of the generic parameters of the container and of the function.
    outer: HashSet<&'a str>,
    own: HashSet<&'a str>,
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
        match temp {
            true => self.top().temp.push(name),
            false => self.top().bound.push(name),
        }
    }

    fn unbind(&mut self, names: Vec<&'a str>) {
        for name in names {
            if let Some(stack) = self.locals.get_mut(name) {
                stack.pop();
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

    /// The pattern of a match arm, up to its guard or `=>`; its names are unknown.
    fn arm(&mut self) {
        let top = self.top();
        top.waiting.clear();
        let old = std::mem::take(&mut top.temp);
        self.unbind(old);
        self.reset();
        for name in self.pattern(&["=>", "if"]).names {
            self.bind(name, None, true);
        }
    }

    fn is_generic(&self, name: &str) -> bool {
        self.own.contains(name) || self.outer.contains(name)
    }

    /// A type as written, from the tokens of `span`; a generic parameter is unknown.
    fn type_of(&self, (mut start, end): Span) -> Option<String> {
        let prefix = ["&", "mut", "*", "const", "dyn", "impl"];
        while start < end && prefix.contains(&self.tokens[start].text) {
            start += 1;
        }
        if start == end || self.is_generic(self.tokens[start].text) {
            return None;
        }
        self.written((start, end))
    }

    /// Where the bounds that follow a `+` end: at a `,` or a bracket that closes around them.
    fn after_bounds(&self, mut k: usize, end: usize) -> usize {
        let mut depth = 0usize;
        while k < end {
            match self.tokens[k].text {
                "(" | "[" | "<" => depth += 1,
                ")" | "]" | ">" | "," if depth == 0 => break,
                ")" | "]" | ">" => depth -= 1,
                _ => {}
            }
            k += 1;
        }
        k
    }

    fn written(&self, (start, end): Span) -> Option<String> {
        let mut out = String::new();
        let mut next = start;
        while next < end {
            let k = next;
            next += 1;
            let t = self.tokens[k].text;
            match t {
                "mut" | "dyn" | "impl" | "&" | "\"" => {}
                // Of `A + Send` the first bound is the type.
                "+" => next = self.after_bounds(next, end),
                "," if out.ends_with('<') => {}
                "," | ";" => out = out + t + " ",
                "=" | "->" => out = format!("{out} {t} "),
                // An associated type.
                _ if (t == "Self" || self.is_generic(t))
                    && self.tokens.get(k + 1).is_some_and(|n| n.text == "::") =>
                {
                    return None;
                }
                "Self" => out += self.owner.as_deref()?,
                _ => {
                    if t.starts_with(is_word) && out.ends_with(is_word) {
                        out.push(' ');
                    }
                    out += if self.is_generic(t) { "_" } else { t };
                }
            }
            if out.len() > MAX_TYPE {
                return None;
            }
        }
        let out = out.trim().trim_end_matches("<>");
        (!out.is_empty()).then(|| plain(out))
    }

    /// The names declared by `<..>` at the cursor; their bounds are not read.
    fn generics(&mut self) -> HashSet<&'a str> {
        let mut names = HashSet::new();
        if self.eat("<") {
            loop {
                self.eat("const");
                if is_ident(self.peek()) {
                    names.insert(self.peek());
                }
                self.until(&[","]);
                if !self.eat(",") {
                    break;
                }
            }
            self.eat(">");
        }
        names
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
        self.own = self.generics();
        let params = match self.eat("(") {
            true => self.params(")"),
            false => Vec::new(),
        };
        let ret = self.eat("->").then(|| self.until(&["{", "where"]));
        if self.eat("where") {
            self.until(&["{"]);
        }
        let bindings = params.into_iter().map(|(pattern, ty)| Let {
            pattern,
            known: Some(typed(ty.and_then(|t| self.type_of(t)))),
        });
        (bindings.collect(), ret.and_then(|r| self.type_of(r)))
    }

    /// The generic parameters of an `impl` or `trait`, into `outer`.
    fn container(&mut self) {
        self.skip_attributes();
        while self.pos < self.end && !matches!(self.peek(), "impl" | "trait") {
            self.pos += 1;
        }
        if !self.eat("impl") {
            self.pos += 2;
        }
        self.outer = self.generics();
        // `impl<T> Ext for T`: `Self` is no type.
        let owner = self.owner.take();
        self.owner = owner.filter(|o| !self.outer.contains(o.as_str()));
    }

    fn fields(&mut self) {
        self.outer = HashSet::new();
        self.skip_attributes();
        let line = self.tokens.get(self.pos).map_or(0, |t| t.line);
        if !self.eat("struct") {
            return;
        }
        let owner = plain(self.peek());
        self.pos += 1;
        self.own = self.generics();
        if self.eat("where") {
            self.until(&["{"]);
        }
        if !self.eat("{") {
            return;
        }
        // Named fields have the shape of parameters.
        for (pattern, ty) in self.params("}") {
            let ty = ty.and_then(|t| self.type_of(t));
            if let Some((name, ty)) = pattern.names.first().zip(ty) {
                self.out.types.push(TypeFact {
                    owner: owner.clone(),
                    name: plain(name),
                    ty,
                    line,
                });
            }
        }
    }

    /// Scans a `fn`, `const` or `static` declaration.
    fn declaration(&mut self, kind: &str) {
        self.frames.clear();
        self.reset();
        self.locals = HashMap::new();
        self.own = HashSet::new();
        self.skip_attributes();
        while self.pos < self.end && self.peek() != kind {
            self.pos += 1;
        }
        self.pos += 1;
        self.eat("mut");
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
            // The methods of local types are no declarations of the graph.
            for k in self.pos..self.end {
                if matches!(self.at(k), "struct" | "enum") {
                    self.own.insert(self.at(k + 1));
                }
            }
            ret
        } else {
            let span = self.eat(":").then(|| self.until(&["="]));
            span.and_then(|s| self.type_of(s))
        };
        if let Some(ty) = ty {
            self.out.results.push((self.from, ty));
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

    /// Past the `;` outside all brackets from the cursor on, or past the body of a `fn`.
    fn item_end(&self, kind: &str) -> usize {
        let mut depth = 0usize;
        for k in self.pos..self.end {
            match self.at(k) {
                "{" | "(" | "[" => depth += 1,
                t @ ("}" | ")" | "]") => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 && t == "}" && kind == "fn" {
                        return k + 1;
                    }
                }
                ";" if depth == 0 => return k + 1,
                _ => {}
            }
        }
        self.end
    }

    fn token(&mut self) {
        let t = self.peek();
        let previous = self.at(self.pos.wrapping_sub(1));
        self.pos += 1;
        match t {
            "{" => self.open_block(previous),
            "(" => self.open(match self.ended {
                true => Kind::Value(None),
                false => Kind::Group,
            }),
            "[" => {
                let element = step(self.cur.take(), Step::Elem);
                self.open(Kind::Index(element));
            }
            ")" | "]" | "}" => self.close(),
            "." => self.member(),
            "?" => self.cur = step(self.cur.take(), Step::Unwrap),
            ";" => self.statement(),
            "," => {
                if matches!(self.top().kind, Kind::Match) {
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
                self.top().cond = None;
            }
            "=" if self.peek() != "=" => self.reset(),
            "#" => {
                self.eat("!");
                if self.peek() == "[" {
                    self.skip_group();
                }
            }
            "|" => self.pipe(previous),
            ".." => {
                if let Kind::Index(result) = &mut self.top().kind {
                    *result = None;
                }
                self.eat("=");
                self.taint();
            }
            // `&&` in a `let` chain: the names before it are bound, as unknown.
            "&" if self.peek() == "&" && !self.top().waiting.is_empty() => {
                self.pos += 1;
                self.forget_waiting();
            }
            // Unary `&` and `*` keep the start of the expression.
            "&" | "*" if !self.ended => {}
            // `<T as Trait>::name`: a method of a type that is not read.
            "::" if previous == ">" => {
                while is_ident(self.peek()) && self.at(self.pos + 1) == "::" {
                    self.pos += 2;
                }
                let name = self.peek();
                self.pos += 1;
                if is_lower(name) {
                    self.emit(name, RefTarget::Method(None));
                }
                self.value(None);
            }
            "::" => {}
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
        self.reset();
    }

    fn open_block(&mut self, previous: &str) {
        // In a condition, a `{` with no expression before it is a block of the condition.
        if self.top().cond.is_some() && !self.ended && previous != ".." {
            return self.open(Kind::Group);
        }
        let parent = self.top();
        let matching = std::mem::take(&mut parent.matching);
        let waiting = std::mem::take(&mut parent.waiting);
        let from = parent.cond.take().unwrap_or(usize::MAX);
        let bound = parent.temp.split_off(from.min(parent.temp.len()));
        let value = self.result();
        let kind = if matching { Kind::Match } else { Kind::Block };
        self.open(kind);
        let block = self.top();
        block.arm_body = previous == "=>";
        block.bound = bound;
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

    /// Binds the names that wait for a block, as unknown.
    fn forget_waiting(&mut self) {
        for binding in std::mem::take(&mut self.top().waiting) {
            self.bind_pattern(binding.pattern, None, true);
        }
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
        match frame.kind {
            Kind::Group => self.value(value),
            Kind::Value(result) | Kind::Index(result) => self.value(result),
            Kind::Block | Kind::Match => {
                self.cur = None;
                self.ended = false;
                let next_arm = frame.arm_body && !matches!(self.peek(), "." | "?" | "}");
                if next_arm && matches!(self.top().kind, Kind::Match) {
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
        top.cond = None;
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
            self.emit(name, RefTarget::Method(recv.clone()));
            self.pos += 1;
            self.open(Kind::Value(step(recv, Step::Method(plain(name)))));
        } else {
            self.value(step(recv, Step::Field(plain(name))));
        }
    }

    fn emit(&mut self, name: &str, target: RefTarget) {
        let line = self.tokens[self.pos - 1].line;
        self.out.refs.push(UnresolvedRef {
            from: self.from,
            name: plain(name),
            target,
            line,
        });
    }

    /// True for a path that starts at a type only the caller of the code knows.
    fn is_open(&self, path: &[&str]) -> bool {
        path.len() > 1 && (path[0] == "Self" || self.is_generic(path[0]))
    }

    fn emit_path(&mut self, path: &[&str]) {
        if let Some((name, qualifier)) = path.split_last() {
            let target = match self.is_open(path) {
                true => RefTarget::Method(None),
                false => RefTarget::Path(qualifier.iter().map(|s| plain(s)).collect()),
            };
            self.emit(name, target);
        }
    }

    /// `|params|` of a closure, or the operator.
    fn pipe(&mut self, previous: &str) {
        if self.ended || matches!(previous, "}" | ")") {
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
        for (pattern, ty) in self.params("|") {
            let value = ty.and_then(|t| typed(self.type_of(t)));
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
                if top.cond.is_some() {
                    top.waiting.push(binding);
                } else {
                    top.pending = Some(binding);
                }
            }
            "if" | "while" | "match" => {
                // Nested in a condition, it has blocks of its own: waiting names are unknown.
                self.forget_waiting();
                let top = self.top();
                top.cond = Some(top.temp.len());
                top.matching = t == "match";
            }
            "for" if self.peek() != "<" => {
                let mut pattern = self.pattern(&["in"]);
                if self.eat("in") {
                    pattern.step = pattern.step.map(|_| Some(Step::Elem));
                    self.reset();
                    let top = self.top();
                    top.cond = Some(top.temp.len());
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
            // The type of a cast is not read.
            "as" => self.taint(),
            // Local items that declare no values.
            "use" | "struct" | "enum" | "type" if t == "use" || is_ident(self.peek()) => {
                if self.peek() != "<" {
                    self.until(&["{"]);
                    if self.peek() == "{" {
                        self.skip_group();
                    }
                }
            }
            // From a local `impl` or `trait` on, `Self` is unknown.
            "impl" | "trait" => {
                self.until(&["{"]);
                self.owner = None;
            }
            "fn" if is_ident(self.peek()) => {
                self.pos += 1;
                let outer_generics = std::mem::take(&mut self.own);
                let (params, _) = self.signature();
                self.own = outer_generics;
                self.top().waiting.extend(params);
                self.reset();
            }
            "const" | "static" if self.at(self.pos + 1) == ":" => drop(self.until(&["="])),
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
        let own = matches!(first, "Self" | "self");
        let owner = self.owner.as_ref().filter(|_| own).cloned();
        if let ("Self", Some(owner)) = (first, &owner) {
            path[0] = owner;
        }
        let Some(&name) = path.last().filter(|_| path.len() <= MAX_PATH) else {
            return self.value(None);
        };
        let single = path.len() == 1;
        let local = self.locals.get(name).and_then(|s| s.last()).cloned();
        let local = local.filter(|_| single);
        let upper = name.starts_with(char::is_uppercase);
        // In `E::Variant` the type is `E`.
        let camel = |s: &str| s.starts_with(char::is_uppercase) && !is_screaming(s);
        let variant = matches!(path[..], [.., a, b] if camel(a) && camel(b));
        let written = &path[..path.len() - usize::from(variant)];
        let generic = self.is_generic(first);
        let type_path =
            || typed(Some(plain(&written.join("::"))).filter(|p| p.len() <= MAX_TYPE && !generic));
        match self.peek() {
            "(" => {
                let wraps = matches!(name, "Some" | "Ok" | "Err");
                let kind = if upper && !wraps {
                    Kind::Value(type_path())
                } else if wraps || local.is_some() || name == "self" {
                    Kind::Value(None)
                } else {
                    let open = self.is_open(&path);
                    self.emit_path(&path);
                    Kind::Value(item(path).filter(|_| !open))
                };
                self.pos += 1;
                self.open(kind);
            }
            "!" if self.at(self.pos + 1) != "=" => {
                self.pos += 1;
                if matches!(self.peek(), "(" | "[" | "{") {
                    self.pos += 1;
                    self.open(match name {
                        "matches" => Kind::Match,
                        _ => Kind::Value(None),
                    });
                }
            }
            "{" if upper && self.top().cond.is_none() => {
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
                    let stands = matches!(
                        previous,
                        "(" | "[" | "{" | "|" | "," | "&" | "=" | ":" | "=>" | "return"
                    ) && matches!(next, ")" | "," | ";" | "}" | "]" | "as");
                    if is_lower(name) && (!single || stands) {
                        self.emit_path(&path);
                    }
                    self.value(None);
                }
            }
        }
    }

    /// Every `use` item; the prefixes of nested groups are on an explicit stack.
    fn imports(&mut self) {
        // Per open brace: its line and the imports waiting before it.
        let mut blocks: Vec<(usize, usize)> = Vec::new();
        let mut waiting: Vec<usize> = Vec::new();
        while self.pos < self.end {
            let k = self.pos;
            self.pos += 1;
            match self.at(k) {
                "{" => blocks.push((self.tokens[k].line, waiting.len())),
                "}" => {
                    if let Some((line, from)) = blocks.pop() {
                        for i in waiting.drain(from..) {
                            self.out.imports[i].lines = (line, self.tokens[k].line);
                        }
                    }
                }
                _ => {}
            }
            if self.at(k) != "use" || self.peek() == "<" {
                continue;
            }
            let first = self.out.imports.len();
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
            waiting.extend(first..self.out.imports.len());
        }
    }

    fn import(&mut self, path: &[&str], name: &str, alias: Option<String>) {
        self.out.imports.push(RawImport {
            path: path.iter().map(|s| plain(s)).collect(),
            name: plain(name),
            alias,
            lines: (0, usize::MAX),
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
        end,
        ..Scanner::default()
    };
    scanner.imports();
    // Where the enclosing `impl` / `trait` ends.
    let mut container_end = (0, 0);
    // Past what is read already; a line may hold several declarations.
    let mut next = 0;
    for (from, span) in spans.iter().enumerate() {
        if span.start() > container_end {
            scanner.owner = None;
            scanner.outer = HashSet::new();
        }
        let first = scanner.tokens.partition_point(|t| t.line < span.line_start);
        scanner.pos = first.max(next);
        scanner.end = scanner.tokens.partition_point(|t| t.line <= span.line_end);
        scanner.from = from;
        if matches!(span.kind, "fn" | "const" | "static" | "struct") {
            while scanner.pos < scanner.end && scanner.peek() != span.kind {
                scanner.pos += 1;
            }
            // Another declaration on the last line: read this one only.
            let shared = spans
                .get(from + 1)
                .is_some_and(|n| n.line_start <= span.line_end);
            if shared {
                scanner.end = scanner.item_end(span.kind);
            }
        }
        match span.kind {
            "impl" | "trait" => {
                container_end = span.end();
                let signature = plain(&span.signature);
                let name = symbol_name(&SymbolSpan {
                    signature,
                    ..span.clone()
                });
                scanner.owner = Some(name).filter(|n| !n.is_empty());
                scanner.container();
            }
            "struct" => scanner.fields(),
            "fn" | "const" | "static" => {
                let owner = scanner.owner.clone();
                scanner.declaration(span.kind);
                scanner.owner = owner;
            }
            _ => {}
        }
        next = scanner.pos;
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

    /// `a::f` is a call or a value use, `Type|m` a method call, `_` an unknown receiver.
    fn show(r: &UnresolvedRef) -> String {
        match &r.target {
            RefTarget::Path(path) => {
                let mut segments = path.clone();
                segments.push(r.name.clone());
                segments.join("::")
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
                &["_|make", "std::mem::drop"],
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
            // No name of a pattern is a reference or keeps an outer type.
            (
                "fn f(a: A, path: P) { matches!(a, Some(path) if path.ok()); path.go() }",
                &["_|ok", "P|go"],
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
                    "Foo::new",
                    "_|map",
                    "parse",
                    "util::hash",
                    "run",
                    "handler",
                    "x",
                ],
            ),
            ("fn f(x: u8) -> u8 { let y = x; g(x, y); y }", &["g"]),
            ("fn f() -> S { S { run: go } }", &["go"]),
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
            ("fn f(a: A) { (a as B).run(); (a + 1).run(); (!a).run(); (a, 1).run() }", &["_|run", "_|run", "_|run", "_|run"]),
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
                &["R|get", "_|ok", "_|run", "_|run", "_|run"],
            ),
            ("fn f(a: A, b: A) { let x = if c { a } else { b }; x.run() }", &["_|run"]),
            // A `let` waits for its `;`, past the blocks of its value.
            (
                "fn f(x: X, y: X) { let a = if c { x } else { y }; let b = match d { _ => 0 }; g(a, b) }",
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
                &["V|iter", "V.iter()|for_each", "_|run", "V|map", "X|run", "V|fold", "_|run"],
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
                &["_|x", "Go|y", "Send|z"],
            ),
            ("fn f<T, U>(a: T, b: U) where U: ?Sized + Go<u8> { a.x(); b.y() }", &["_|x", "_|y"]),
            (
                "struct S<T>(T);\nimpl<T: Run> S<T> {\n fn f(&self, t: T, o: &Self) { t.a(); o.b() }\n}",
                &["_|a", "S|b"],
            ),
            ("fn f((a, b): (A, B), x: Cow<'_, str>) { a.run(); x.run() }", &["_|run", "Cow<str>|run"]),
        ]);
    }

    #[test]
    fn let_chains_closures_and_let_else() {
        check(&[
            (
                "fn f(a: A, b: B) { if let Some(x) = a.get() && let Some(y) = b.other() { x.run() } x.run() }",
                &["A|get", "B|other", "_|run", "_|run"],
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
                &["_|a", "_|b", "_|c"],
            ),
            (
                "fn f(a: A) { let v = parse::<[u8; 4]>(a); h(v) }",
                &["parse", "h"],
            ),
            ("fn a() {} fn b() { c() }", &["c"]),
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
            ("const A: u8 = if x() { y() } else { z() }; fn b() { c() }", &["x", "y", "z", "c"]),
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
                &["_|take", "_|map", "g"],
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
                &["_|run"],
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
                &["dyn::T|type", "dyn::T.in|as", "match::fn", "g", "mod::as"],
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
        assert_eq!(facts, ["\"struct\" in mod::X"]);
    }

    #[test]
    fn declared_types() {
        let source = "pub struct S<'a, T> {\n    #[serde(default)]\n    pub(crate) a: &'a [Foo],\n    b: HashMap<String, Vec<u8>>,\n    c: T,\n}\nstruct P(pub A, B);\nimpl S<'_, u8> {\n    fn make() -> Result<Self, E> { x() }\n    fn item(&self) -> Self::Out { x() }\n}\nconst N: usize = 1;\nstatic mut M: &str = \"\";\n";
        let found = run(source);
        let mut got: Vec<String> = found
            .types
            .iter()
            .map(|t| format!("{} {} {}", t.owner, t.name, t.ty))
            .collect();
        got.extend(found.results.iter().map(|(i, t)| format!("{i} {t}")));
        let want = [
            "S a [Foo]",
            "S b HashMap<String, Vec<u8>>",
            "3 Result<S, E>",
            "5 usize",
            "6 str",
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
    fn generic_paths_and_variants() {
        check(&[
            // A lifetime is no generic name.
            (
                "fn f<'a>(v: &'a Arc<Store>) { v.fetch() }",
                &["Arc<Store>|fetch"],
            ),
            (
                "fn f() { E::One(1).act(); let e = E::Two { a: 1 }; e.act(); E::Three.act() }",
                &["E|act", "E|act", "E|act"],
            ),
            (
                "fn f<T>() { <T as a::Trait>::name(1); <A as From<u8>>::from(1); <T>::new() }",
                &["_|name", "_|from", "_|new"],
            ),
            (
                "impl<T> Ext for T {\n fn f(&self) { Self::x() }\n}",
                &["_|x"],
            ),
            (
                "fn f<Item: Make>() { Item::make().run(); g(Item::one) }",
                &["_|make", "_|run", "g", "_|one"],
            ),
        ]);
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
