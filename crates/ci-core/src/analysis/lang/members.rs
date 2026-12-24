//! Declarations that the adapters do not report as spans: fields, properties, enum
//! variants, constants, variables and re-exports outside functions.

use std::cmp::Reverse;

use super::python::is_public_name;
use super::text::{blank, is_assign, is_ident_char, strip_annotations, Flavor};
use super::{SymbolSpan, WHOLE_LINES};

/// A public or private declaration that adapters do not report as a span: a field, property,
/// interface member, enum variant, constant, variable, alias or re-export.
pub(crate) struct Member {
    /// Declared name; empty for `export *` and `export default <expression>`.
    pub name: String,
    /// `kind` is `MEMBER`; `signature` is the header without value and body.
    pub span: SymbolSpan,
}

pub(crate) const MEMBER: &str = "member";
pub(super) const NAMESPACE: &str = "namespace";

const FUNCTION_KINDS: &[&str] = &["fun", "func", "method", "function"];
const CONTAINER_KINDS: &[&str] = &[
    "class",
    "interface",
    "object",
    "enum",
    "record",
    "struct",
    "union",
    "type",
];
pub(super) const SCRIPT_EXTENSIONS: &str = "ts tsx js jsx mjs cjs mts cts astro vue svelte";
/// Words of a Java / C# / Kotlin declaration before its type or keyword.
const MODIFIERS: &str = "public protected private internal static final abstract sealed \
    override virtual open readonly const volatile transient new unsafe extern partial required \
    event lateinit actual expect external inline vararg";
/// Words that make a Java / C# entry a nested declaration or an indexer instead of a field.
const TYPE_WORDS: &str = "class interface enum record struct namespace delegate this";

/// Whether the space-separated `list` holds `word`.
fn listed(list: &str, word: &str) -> bool {
    list.split(' ').any(|w| w == word)
}

/// Where an entry of a block ends, besides `;` and a closing `}`: a set of the flags below.
type Split = u8;
const COMMA: Split = 1;
const LINES: Split = 2;
/// `<` / `>` of generics nest like brackets.
const ANGLES: Split = 4;
/// A column-0 export line starts an entry: a regex literal may leave a bracket open.
const EXPORTS: Split = 8;
/// Python: only a bracket or a trailing `\` continues a line, and `}` ends nothing.
const INDENTED: Split = 16;

const LIST: Split = COMMA | ANGLES;
const SCRIPT: Split = LINES | EXPORTS;
const OBJECT: Split = LINES | LIST;
const ALIAS: Split = LINES | ANGLES;
const PYTHON: Split = LINES | INDENTED;

/// Line ranges sorted by start, longest first, each with the largest end up to it.
pub(super) struct Nesting(Vec<((usize, Reverse<usize>), usize)>);

impl Nesting {
    pub(super) fn new<'a>(spans: impl Iterator<Item = &'a SymbolSpan>) -> Self {
        let key = |s: &SymbolSpan| ((s.line_start, Reverse(s.line_end)), s.line_end);
        let mut all: Vec<_> = spans.map(key).collect();
        all.sort_unstable();
        for i in 1..all.len() {
            all[i].1 = all[i].1.max(all[i - 1].1);
        }
        Self(all)
    }

    /// Whether a range that sorts before `start..=bound` reaches the line `end`.
    pub(super) fn covers(&self, start: usize, bound: usize, end: usize) -> bool {
        let before = self.0.partition_point(|r| r.0 < (start, Reverse(bound)));
        before > 0 && self.0[before - 1].1 >= end
    }
}

fn next_code(code: &[char], from: usize, to: usize) -> Option<usize> {
    (from..to).find(|&k| !code[k].is_whitespace())
}

/// The entry that starts at `from`: the end of its text and the start of the next one.
fn entry(code: &[char], from: usize, to: usize, split: Split) -> (usize, usize) {
    let mut open: Vec<char> = Vec::new();
    let (mut before, mut last) = (None, None);
    // Whether a blank is in front of the last operator: `60 *`, not `a.*` or `String?`.
    let mut spaced = false;
    let angles_only = |open: &[char]| open.iter().all(|&o| o == '<');
    let has = |flag: Split| split & flag != 0;
    for i in from..to {
        let c = code[i];
        let prev = i.checked_sub(1).map_or(' ', |k| code[k]);
        match c {
            '(' | '[' | '{' => open.push(c),
            ')' | ']' => {
                while open.last() == Some(&'<') {
                    open.pop();
                }
                open.pop();
            }
            '}' if has(INDENTED) => {
                open.pop();
            }
            '}' => {
                if let Some(at) = open.iter().rposition(|&o| o == '{') {
                    open.truncate(at);
                    let continues = next_code(code, i + 1, to).is_some_and(|k| {
                        // An attribute on the next line starts a new entry.
                        "=,;.|&)>".contains(code[k])
                            || (code[k] == '[' && !code[i..k].contains(&'\n'))
                    });
                    if angles_only(&open) && !continues {
                        return (i + 1, i + 1);
                    }
                }
            }
            // A generic `<` sticks to the name before it, a comparison usually does not.
            '<' if has(ANGLES)
                && (is_ident_char(prev) || prev == '.')
                && !matches!(code.get(i + 1), Some('<' | '=')) =>
            {
                open.push(c)
            }
            '>' if open.last() == Some(&'<') && !matches!(prev, '-' | '=') => {
                open.pop();
            }
            ';' if angles_only(&open) => return (i, i + 1),
            ',' if has(COMMA) && open.is_empty() => return (i, i + 1),
            '\n' if has(EXPORTS)
                && ["export ", "exports.", "module.exports"]
                    .iter()
                    .any(|p| starts(&code[i + 1..to], p)) =>
            {
                return (i, i + 1)
            }
            '\n' if has(LINES) && open.is_empty() => {
                let continues = if has(INDENTED) {
                    last == Some('\\')
                } else {
                    last.is_none_or(|l| match l {
                        '?' | '*' | '/' | '!' => spaced,
                        '+' | '-' => before != last,
                        _ => "=,.|&:(<%^".contains(l),
                    }) || (last == Some('>') && before == Some('='))
                        || next_code(code, i, to).is_some_and(|k| ".?:=|&+,)>".contains(code[k]))
                };
                if !continues {
                    return (i, i + 1);
                }
            }
            _ => {}
        }
        if !c.is_whitespace() {
            spaced = prev.is_whitespace() || (spaced && last == Some(c));
            before = last;
            last = Some(c);
        }
    }
    (to, to)
}

fn starts(code: &[char], prefix: &str) -> bool {
    prefix
        .chars()
        .enumerate()
        .all(|(k, c)| code.get(k) == Some(&c))
}

/// `(start, end)` of the entries of `from..to`.
fn pieces(code: &[char], mut from: usize, to: usize, split: Split) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    while let Some(start) = next_code(code, from, to) {
        let (end, next) = entry(code, start, to, split);
        out.push((start, end));
        from = next;
    }
    out
}

/// [`pieces`], each without its leading annotations.
fn entries(code: &[char], from: usize, to: usize, split: Split) -> Vec<(usize, usize)> {
    let mut out = pieces(code, from, to, split);
    for (start, end) in &mut out {
        *start = skip_annotations(code, *start, *end);
    }
    out
}

fn string(chars: &[char]) -> String {
    chars.iter().collect()
}

/// `text` on one line.
fn one_line(text: &[char]) -> String {
    string(text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn skip_annotations(code: &[char], from: usize, to: usize) -> usize {
    let Some(from) = next_code(code, from, to) else {
        return to;
    };
    let text = string(&code[from..to]);
    from + text.chars().count() - strip_annotations(&text).chars().count()
}

/// The identifier at or after `from`: its start and end (equal when there is none).
fn ident(code: &[char], from: usize, to: usize) -> (usize, usize) {
    let start = next_code(code, from, to).unwrap_or(to);
    let end = (start..to).find(|&k| !is_ident_char(code[k])).unwrap_or(to);
    (start, end)
}

/// Position after the annotations and modifiers at `from`, and the modifiers.
fn modifiers(code: &[char], mut from: usize, to: usize) -> (usize, Vec<String>) {
    let mut found = Vec::new();
    loop {
        let (start, end) = ident(code, skip_annotations(code, from, to), to);
        let word = string(&code[start..end]);
        if !listed(MODIFIERS, &word) {
            return (start, found);
        }
        found.push(word);
        from = end;
    }
}

/// First position at bracket depth 0 where `found` holds.
fn top(
    code: &[char],
    from: usize,
    to: usize,
    mut found: impl FnMut(usize) -> bool,
) -> Option<usize> {
    let mut depth = 0usize;
    for (k, &c) in code.iter().enumerate().take(to).skip(from) {
        if depth == 0 && found(k) {
            return Some(k);
        }
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    None
}

/// The first assigning `=` at depth 0.
fn assign(code: &[char], from: usize, to: usize) -> Option<usize> {
    top(code, from, to, |k| code[k] == '=' && is_assign(code, k))
}

/// The bracket that closes the one at `open`; `to` when there is none.
fn closing(code: &[char], open: usize, to: usize) -> usize {
    top(code, open + 1, to, |k| matches!(code[k], ')' | ']' | '}')).unwrap_or(to)
}

/// Whether the `<` from `from` up to `k` are all closed; `k` must not decrease, so a whole
/// scan is linear.
fn angles_closed(mut from: usize) -> impl FnMut(&[char], usize) -> bool {
    let mut open = 0isize;
    move |code, k| {
        for &c in &code[from..k] {
            open += isize::from(c == '<') - isize::from(c == '>');
        }
        from = k;
        open <= 0
    }
}

/// The block from the first `{` at depth 0 to its matching `}`, without the braces.
fn block(code: &[char], from: usize, to: usize) -> Option<(usize, usize)> {
    // Not the `{` of an object type among generic arguments.
    let mut closed = angles_closed(from);
    let open = top(code, from, to, |k| code[k] == '{' && closed(code, k))?;
    Some((open + 1, closing(code, open, to)))
}

/// Position after the `@` decorators at `from`.
fn skip_decorators(code: &[char], from: usize, to: usize) -> usize {
    match next_code(code, from, to) {
        Some(at) if code[at] == '@' => skip_annotations(code, at, to),
        at => at.unwrap_or(to),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Lang {
    Go,
    Jvm,
    Kotlin,
    Rust,
    Script,
    Python,
    Bsl,
}

/// The two views of one source, equal in length, and the members found so far.
struct Scan {
    /// Comments and literals blanked.
    code: Vec<char>,
    /// Comments blanked, literals kept.
    text: Vec<char>,
    cs: bool,
    rust: bool,
    /// Inside a `declare` block, where namespaces need no `export`.
    ambient: bool,
    /// Positions of the line breaks.
    breaks: Vec<usize>,
    found: Vec<(usize, Member)>,
}

impl Scan {
    /// Where the value or body of the entry starts; `to` when it has neither.
    fn cut(&self, from: usize, to: usize) -> usize {
        let code = &self.code;
        top(code, from, to, |k| match code[k] {
            '{' => true,
            '=' if code.get(k + 1) == Some(&'>') => self.cs,
            '=' => is_assign(code, k),
            _ => false,
        })
        .unwrap_or(to)
    }

    /// The text of `from..to` on one line, literals kept.
    fn collapse(&self, from: usize, to: usize) -> String {
        one_line(&self.text[from..to])
    }

    /// The identifier or quoted name at or after `from`, as text, with its position.
    fn word(&self, from: usize, to: usize) -> (String, usize, usize) {
        let (at, mut end) = ident(&self.code, from, to);
        // A quoted name is the run of its blanked literal.
        while at < to && self.code[at] == '\0' && end < to && self.code[end] == '\0' {
            end += 1;
        }
        (string(&self.code[at..end]), at, end)
    }

    /// Where the 0-based `line` starts.
    fn offset(&self, line: usize) -> usize {
        match line {
            0 => 0,
            _ => self.breaks.get(line - 1).map_or(self.code.len(), |k| k + 1),
        }
    }

    fn line(&self, at: usize) -> usize {
        1 + self.breaks.partition_point(|&k| k < at)
    }

    /// Records `name`, declared on the line of `at`.
    fn add(&mut self, at: usize, name: String, signature: String, public: bool) {
        self.record((at, at), MEMBER, name, signature, public);
    }

    /// Records an entry over the lines of `at..=end`.
    fn record(
        &mut self,
        (at, end): (usize, usize),
        kind: &'static str,
        name: String,
        signature: String,
        public: bool,
    ) {
        let column = |at| at - self.offset(self.line(at) - 1);
        // A Rust line may hold several declarations.
        let columns = match self.rust {
            true => (column(at), column(end)),
            false => WHOLE_LINES,
        };
        let span = SymbolSpan {
            columns,
            kind,
            signature,
            is_public: public,
            line_start: self.line(at),
            line_end: self.line(end),
        };
        self.found.push((at, Member { name, span }));
    }

    /// The identifier that ends `from..to`, trailing blanks aside: its start and end.
    fn last_word(&self, from: usize, mut to: usize) -> (usize, usize) {
        while to > from && self.code[to - 1].is_whitespace() {
            to -= 1;
        }
        let mut at = to;
        while at > from && is_ident_char(self.code[at - 1]) {
            at -= 1;
        }
        (at, to)
    }

    /// The name that is all of `from..to`, if that is one.
    fn lone_name(&self, from: usize, to: usize) -> Option<String> {
        let (name, _, after) = self.word(from, to);
        let alone = next_code(&self.code, after, to).is_none_or(|k| self.code[k] == ';');
        let value = name.starts_with(|c: char| c == '\0' || c.is_ascii_digit())
            || listed("true false null undefined", &name);
        (alone && !name.is_empty() && !value).then_some(name)
    }

    /// Records the name at `at..end`, declared by the entry that starts at `from`.
    fn push(&mut self, (from, to): (usize, usize), at: usize, end: usize, public: bool) {
        let cut = self.cut(from, to);
        let mut signature = self.collapse(from, cut);
        let name = string(&self.text[at..end]).replace(['\'', '"'], "");
        if at >= cut {
            signature = format!("{signature}, {name}");
        }
        self.add(at, name, signature, public);
    }

    /// Java / C#: `<modifiers> <Type> NAME [= v] {, NAME [= v]}` and C# properties.
    fn field(&mut self, from: usize, to: usize) {
        let (start, words) = modifiers(&self.code, from, to);
        let cut = self.cut(start, to);
        let head = string(&self.code[start..cut]);
        // The first name ends the head: `int a`, `int a[]`, or `int a, b` up to a value.
        let (first, _) = entry(&self.code, start, to, LIST);
        let declaration = string(&self.code[start..first.min(cut)]);
        let trimmed = declaration.trim_end_matches(|c: char| c.is_whitespace() || "[]".contains(c));
        let kind = trimmed.trim_end_matches(is_ident_char);
        let name = &trimmed[kind.len()..];
        if head.contains('(')
            || kind.trim().is_empty()
            || name.is_empty()
            || head
                .split(|c| !is_ident_char(c))
                .any(|w| listed(TYPE_WORDS, w))
        {
            return;
        }
        let public = words.iter().any(|w| w == "public" || w == "protected");
        let at = start + kind.chars().count();
        let head = self.collapse(from, at);
        self.declare(&head, at, first, public);
        for (start, end) in entries(&self.code, first + 1, to, LIST) {
            let (at, after) = ident(&self.code, start, end);
            let rest = next_code(&self.code, after, end);
            if at < after && rest.is_none_or(|k| "=[".contains(self.code[k])) {
                self.declare(&head, start, end, public);
            }
        }
    }

    /// Records the name at `from` of a list, under `head` and without the other names.
    fn declare(&mut self, head: &str, from: usize, to: usize, public: bool) {
        let (name, at, _) = self.word(from, to);
        let piece = self.collapse(at, self.cut(at, to));
        self.add(at, name, format!("{head} {piece}"), public);
    }

    /// Kotlin: `val` / `var`, extension receivers included.
    fn property(&mut self, from: usize, to: usize) {
        let (start, words) = modifiers(&self.code, from, to);
        let (start, end) = ident(&self.code, start, to);
        if !matches!(string(&self.code[start..end]).as_str(), "val" | "var") {
            return;
        }
        let cut = self.cut(end, to);
        let code = &self.code;
        // The name ends before the type, a delegate or a getter.
        let mut closed = angles_closed(end);
        let stop = top(code, end, cut, |k| {
            let clause = code[k - 1].is_whitespace()
                && ["by ", "get("].iter().any(|p| starts(&code[k..cut], p));
            (clause || matches!(code[k], ':' | '(')) && closed(code, k)
        });
        let (at, after) = self.last_word(end, stop.unwrap_or(cut));
        if at < after {
            let public = !words.iter().any(|w| w == "private");
            self.push((from, to), at, after, public);
        }
    }

    /// `val` / `var` parameters of a Kotlin primary constructor in the class header `from..to`.
    fn constructor(&mut self, from: usize, to: usize) {
        let code = &self.code;
        // Not a `:` or a `(` of a function type among the type parameters.
        let mut closed = angles_closed(from);
        let header = top(code, from, to, |k| {
            matches!(code[k], '(' | '{' | ':') && closed(code, k)
        });
        let Some(open) = header.filter(|&k| code[k] == '(') else {
            return;
        };
        let close = top(code, open + 1, to, |k| code[k] == ')').unwrap_or(to);
        for (start, end) in entries(&self.code, open + 1, close, LIST) {
            self.property(start, end);
        }
    }

    /// Entries of a class-like block or of a Kotlin file.
    fn class_body(&mut self, from: usize, to: usize, kotlin: bool) {
        let split = if kotlin { LINES } else { 0 };
        for (start, end) in entries(&self.code, from, to, split) {
            if kotlin {
                self.property(start, end);
            } else {
                self.field(start, end);
            }
        }
    }

    /// Variants up to the first `;`, then the rest of the block by the class rules.
    fn enum_body(&mut self, mut from: usize, to: usize, kotlin: bool) {
        while let Some(start) = next_code(&self.code, from, to) {
            let (end, next) = entry(&self.code, start, to, COMMA);
            let (_, at, after) = self.word(skip_annotations(&self.code, start, end), end);
            if at < after {
                self.push((at, after), at, after, true);
            }
            from = next;
            if self.code.get(end) == Some(&';') {
                return self.class_body(from, to, kotlin);
            }
        }
    }

    /// Java, C#, Kotlin, TS and Rust: the blocks of the container spans outside functions.
    fn containers(&mut self, spans: &[SymbolSpan], lang: Lang) {
        let functions = spans.iter().filter(|s| FUNCTION_KINDS.contains(&s.kind));
        let functions = Nesting::new(functions);
        for span in spans.iter().filter(|s| CONTAINER_KINDS.contains(&s.kind)) {
            if functions.covers(span.line_start, span.line_end, span.line_end) {
                continue;
            }
            let from = self.offset(span.line_start - 1) + span.columns.0;
            let last = self
                .offset(span.line_end - 1)
                .saturating_add(span.columns.1);
            let to = self.offset(span.line_end).min(last.saturating_add(1));
            // A TS span may end at an object type among the generic arguments of its header.
            let to = match lang {
                Lang::Script => self.code.len(),
                _ => to,
            };
            let is_enum = span
                .signature
                .split(|c| !is_ident_char(c))
                .any(|w| w == "enum");
            let kotlin = lang == Lang::Kotlin;
            if kotlin && span.kind == "class" {
                let class = (from..to).find(|&k| starts(&self.code[k..to], "class"));
                if let Some(class) = class {
                    self.constructor(class, to);
                }
            }
            // An alias may have no block at all: its statement is scanned by itself.
            if lang == Lang::Script && span.kind == "type" {
                self.alias(from, span);
                continue;
            }
            let Some((from, to)) = block(&self.code, from, to) else {
                continue;
            };
            match lang {
                Lang::Rust => self.rust_block(span.kind, from, to),
                _ if is_enum => self.enum_body(from, to, kotlin),
                Lang::Script if span.kind == "class" => {
                    for (start, end) in pieces(&self.code, from, to, LINES) {
                        self.script_field(start, end);
                    }
                }
                Lang::Script => self.object_members(from, to),
                _ => self.class_body(from, to, kotlin),
            }
        }
    }

    /// Declarations of a script file or of a `namespace` block.
    fn script(&mut self, from: usize, to: usize) {
        for (start, end) in pieces(&self.code, from, to, SCRIPT) {
            self.statement(start, end, to);
        }
    }

    /// One statement `start..end` of the block that ends at `to`.
    fn statement(&mut self, start: usize, end: usize, to: usize) {
        let start = skip_decorators(&self.code, start, end);
        let (mut exported, mut default) = (None, None);
        let mut from = start;
        let (mut word, mut at, mut after) = self.word(from, end);
        while listed("export default declare abstract async", &word) {
            match word.as_str() {
                "export" => exported = Some(at),
                "default" => default = Some(at),
                _ => {}
            }
            from = after;
            (word, at, after) = self.word(from, end);
        }
        let public = exported.is_some();
        let next = next_code(&self.code, from, end).map(|k| (k, self.code[k]));
        let dotted = self.code.get(after) == Some(&'.');
        if !public && (word == "exports" || (word == "module" && dotted)) {
            return self.commonjs(start, end);
        }
        if let Some(default) = default {
            if !listed("function class interface enum", &word) {
                let name = self.lone_name(from, end).map(|name| format!(" {name}"));
                let signature = format!("export default{}", name.unwrap_or_default());
                self.add(default, String::new(), signature, true);
            }
            return;
        }
        let listed_next = next_code(&self.code, after, end).map(|k| self.code[k]);
        match (word.as_str(), next) {
            (_, Some((k, '{' | '*'))) if public => self.export_list(start, k, end, to),
            ("type", _) if public && matches!(listed_next, Some('{' | '*')) => {
                let k = next_code(&self.code, after, end).unwrap_or(end);
                self.export_list(start, k, end, to)
            }
            // `export = x` and `export import a = b` are their own signatures.
            (word, next) if public && (word == "import" || next.is_some_and(|n| n.1 == '=')) => {
                let signature = self.collapse(start, end);
                self.add(after.min(end), String::new(), signature, true);
            }
            ("const" | "let" | "var", _) => self.variables(start, after, end, public),
            ("namespace" | "module" | "global", _) => {
                let (name, at, last) = self.word(after, end);
                if public && !name.is_empty() {
                    self.push((start, end), at, last, true);
                }
                if let Some((from, to)) = block(&self.code, at.min(end), end) {
                    // Without `export`, a namespace is as public as the `declare` block around
                    // it, and private outside one.
                    let declared = self.collapse(start, at).contains("declare");
                    let ambient = self.ambient || word == "global" || declared;
                    if !public && !ambient && !name.is_empty() {
                        let signature = format!("{word} {name}");
                        self.record((start, to), NAMESPACE, name, signature, false);
                    }
                    let outer = std::mem::replace(&mut self.ambient, ambient);
                    self.script(from, to);
                    self.ambient = outer;
                }
            }
            _ => {}
        }
    }

    /// `export { a, b as c }` and `export * [as ns]`, with or without `from`.
    fn export_list(&mut self, start: usize, at: usize, end: usize, to: usize) {
        // A `from` clause on the far side of the `}` belongs to the statement.
        let stmt_end = match next_code(&self.code, end, to) {
            Some(k) if starts(&self.code[k..to], "from") => entry(&self.code, k, to, SCRIPT).0,
            _ => end,
        };
        if self.code[at] == '*' {
            let signature = self.collapse(start, stmt_end);
            let (word, _, after) = self.word(at + 1, end);
            let (name, at) = if word == "as" {
                let (name, at, _) = self.word(after, end);
                (name, at)
            } else {
                (String::new(), at)
            };
            return self.add(at, name, signature, true);
        }
        let close = closing(&self.code, at, end);
        // Each name has the statement without the other names as its header.
        let (head, tail) = (self.collapse(start, at + 1), self.collapse(close, stmt_end));
        for (from, to) in pieces(&self.code, at + 1, close, LIST) {
            // The exported name is the last word: `a as c`.
            let (at, after) = self.last_word(from, to);
            if at < after {
                let signature = format!("{head} {} {tail}", self.collapse(from, to));
                self.add(at, string(&self.code[at..after]), signature, true);
            }
        }
    }

    /// `const` / `let` / `var`: lists and destructuring.
    fn variables(&mut self, start: usize, from: usize, end: usize, public: bool) {
        let head = self.collapse(start, from);
        for (part, part_end) in pieces(&self.code, from, end, LIST) {
            let (name, at, _) = self.word(part, part_end);
            if name == "enum" {
                return;
            }
            if matches!(self.code[part], '{' | '[') {
                self.pattern(part, part_end, &head, public);
            } else if at == part && !name.is_empty() {
                self.declare(&head, part, part_end, public);
            }
        }
    }

    /// The names bound by the target at `from`: an identifier or a destructuring pattern.
    fn pattern(&mut self, mut from: usize, to: usize, head: &str, public: bool) {
        while from < to && (self.code[from] == '.' || self.code[from].is_whitespace()) {
            from += 1;
        }
        if from < to && matches!(self.code[from], '{' | '[') {
            let close = closing(&self.code, from, to);
            for (part, end) in pieces(&self.code, from + 1, close, LIST) {
                let code = &self.code;
                let renamed = top(code, part, end, |k| code[k] == ':');
                self.pattern(renamed.map_or(part, |k| k + 1), end, head, public);
            }
            return;
        }
        let (name, at, _) = self.word(from, to);
        if !name.is_empty() {
            let signature = format!("{head} {{ {name} }}");
            self.add(at, name, signature, public);
        }
    }

    /// `exports.NAME =`, `module.exports.NAME =` and `module.exports = { a, b: x }`.
    fn commonjs(&mut self, start: usize, end: usize) {
        let code = &self.code;
        let Some(assign) = assign(code, start, end) else {
            return;
        };
        let path = string(&code[start..assign]);
        let path = path.trim_end();
        if path == "module.exports" {
            let value = next_code(code, assign + 1, end).filter(|&k| code[k] == '{');
            let Some(open) = value else {
                if let Some(name) = self.lone_name(assign + 1, end) {
                    let signature = format!("module.exports = {name}");
                    self.add(start, String::new(), signature, true);
                }
                return;
            };
            for (part, part_end) in pieces(code, open + 1, closing(code, open, end), LIST) {
                let code = &self.code;
                let colon = top(code, part, part_end, |k| matches!(code[k], ':' | '('));
                let (at, after) = self.last_word(part, colon.unwrap_or(part_end));
                // A spread `...x` names nothing.
                if at == after || code[part] == '.' {
                    continue;
                }
                let name = string(&code[at..after]);
                // A lone value is in the header: it is the local declaration that is exported.
                let value = colon.filter(|&k| code[k] == ':');
                let signature = match value.and_then(|k| self.lone_name(k + 1, part_end)) {
                    Some(value) => format!("module.exports = {{ {name}: {value} }}"),
                    None => format!("module.exports = {{ {name} }}"),
                };
                self.add(at, name, signature, true);
            }
            return;
        }
        let name = path.strip_prefix("module.").unwrap_or(path);
        if let Some(name) = name.strip_prefix("exports.") {
            if name.chars().all(is_ident_char) {
                let at = start + path.chars().count() - name.chars().count();
                let value = self.lone_name(assign + 1, end);
                let value = value.map_or_else(String::new, |value| format!(" = {value}"));
                let signature = self.collapse(start, assign) + &value;
                self.add(at, name.to_string(), signature, true);
            }
        }
    }

    /// `<decorators> <modifiers> NAME[?!][: T][= v]` of a TS class.
    fn script_field(&mut self, start: usize, end: usize) {
        let mut from = skip_decorators(&self.code, start, end);
        let start = next_code(&self.code, from, end).unwrap_or(end);
        let mut private = false;
        let (name, at, after) = loop {
            let hash = next_code(&self.code, from, end).filter(|&k| self.code[k] == '#');
            private |= hash.is_some();
            let (word, at, after) = self.word(hash.map_or(from, |k| k + 1), end);
            let modifier = listed(
                "public private protected static readonly declare abstract override accessor \
                 async get set",
                &word,
            ) && next_code(&self.code, after, end)
                .is_some_and(|k| is_ident_char(self.code[k]) || "#[*\0".contains(self.code[k]));
            if !modifier {
                break (word, at, after);
            }
            private |= word == "private";
            from = after;
        };
        let follows = next_code(&self.code, after, end).map(|k| self.code[k]);
        if !name.is_empty() && follows.is_none_or(|c| "?!:=".contains(c)) {
            self.push((start, end), at, after, !private);
        }
    }

    /// The members of every object type of the `type` statement at `from`.
    fn alias(&mut self, from: usize, span: &SymbolSpan) {
        let (end, _) = entry(&self.code, from, self.code.len(), ALIAS);
        if let Some(at) = assign(&self.code, from, end) {
            self.objects(at + 1, end);
        }
        // The span of a union ends with its first variant: an entry as public as the alias
        // covers the other lines, and a local export of the name publishes it.
        if self.line(end) > span.line_end {
            let lines = (self.offset(span.line_end), end);
            let (name, signature) = (super::symbol_name(span), span.signature.clone());
            self.record(lines, NAMESPACE, name, signature, span.is_public);
        }
    }

    /// Every `{ .. }` of `from..to`, at any depth.
    fn objects(&mut self, mut from: usize, to: usize) {
        while let Some(open) = (from..to).find(|&k| self.code[k] == '{') {
            let close = closing(&self.code, open, to);
            self.object_members(open + 1, close);
            from = close + 1;
        }
    }

    /// `[readonly] NAME[?][: T]` and `NAME(..): T` of an interface or object type.
    fn object_members(&mut self, from: usize, to: usize) {
        for (start, end) in pieces(&self.code, from, to, OBJECT) {
            let (mut name, mut at, mut after) = self.word(start, end);
            if matches!(name.as_str(), "readonly" | "get" | "set")
                && next_code(&self.code, after, end).is_some_and(|k| is_ident_char(self.code[k]))
            {
                (name, at, after) = self.word(after, end);
            }
            let follows = next_code(&self.code, after, end).map(|k| self.code[k]);
            let named = at == start || self.code[start].is_alphabetic();
            if named
                && !name.is_empty()
                && name != "new"
                && follows.is_none_or(|c| "?:(<".contains(c))
            {
                self.push((start, end), at, after, true);
            }
            self.objects(if named { after } else { start }, end);
        }
    }

    /// Fields of a Rust struct or union and variants of an enum.
    fn rust_block(&mut self, kind: &str, from: usize, to: usize) {
        match kind {
            "struct" | "union" => {
                for (start, end) in entries(&self.code, from, to, LIST) {
                    let (at, public) = self.rust_visibility(start, end);
                    let (name, at, after) = self.word(at, end);
                    let next = next_code(&self.code, after, end);
                    if !name.is_empty() && next.is_some_and(|k| self.code[k] == ':') {
                        self.push((start, end), at, after, public);
                    }
                }
            }
            "enum" => {
                for (start, end) in entries(&self.code, from, to, COMMA) {
                    let (name, at, _) = self.word(start, end);
                    let cut = assign(&self.code, start, end);
                    let signature = self.collapse(start, cut.unwrap_or(end));
                    if !name.is_empty() {
                        self.add(at, name, signature, true);
                    }
                }
            }
            _ => {}
        }
    }

    /// Position after `pub` / `pub(..)` at `from`, and whether it was there.
    fn rust_visibility(&self, from: usize, to: usize) -> (usize, bool) {
        let (word, _, after) = self.word(from, to);
        if word != "pub" {
            return (from, false);
        }
        match next_code(&self.code, after, to) {
            Some(k) if self.code[k] == '(' => (closing(&self.code, k, to) + 1, true),
            _ => (after, true),
        }
    }

    /// `pub use` of a file or of a `mod` block.
    fn rust_items(&mut self, from: usize, to: usize) {
        for (start, end) in entries(&self.code, from, to, 0) {
            let (at, public) = self.rust_visibility(start, end);
            let (word, _, after) = self.word(at, end);
            if word == "use" && public {
                let head = format!("{} ", self.collapse(start, after));
                self.use_tree(after, end, &head);
            } else if word == "mod" {
                if let Some((from, to)) = block(&self.code, after, end) {
                    self.rust_items(from, to);
                }
            }
        }
    }

    /// One member per leaf of a `use` tree; `self` and `*` have no name.
    fn use_tree(&mut self, from: usize, to: usize, head: &str) {
        for (start, end) in pieces(&self.code, from, to, LIST) {
            if let Some(open) = (start..end).find(|&k| self.code[k] == '{') {
                let head = format!("{head}{}", self.collapse(start, open));
                self.use_tree(open + 1, closing(&self.code, open, end), &head);
                continue;
            }
            let (at, after) = self.last_word(start, end);
            let name = string(&self.code[at..after]);
            let name = if name == "self" { String::new() } else { name };
            let signature = format!("{head}{}", self.collapse(start, end));
            self.add(at, name, signature, true);
        }
    }

    /// Python: assignments at column 0 and at the indent of a class body, outside `def`.
    fn python(&mut self) {
        // `(indent, is a def, indent of the body)` of the enclosing classes and functions.
        let mut open: Vec<(usize, bool, Option<usize>)> = Vec::new();
        for (start, end) in pieces(&self.code, 0, self.code.len(), PYTHON) {
            // The lines of a multi-line literal do not close a class or a function.
            if self.code[start] == '\0' {
                continue;
            }
            let indent = start - self.offset(self.line(start) - 1);
            while open.last().is_some_and(|o| o.0 >= indent) {
                open.pop();
            }
            let in_def = open.iter().any(|o| o.1);
            let body = open.last_mut().map(|o| *o.2.get_or_insert(indent));
            let (word, _, _) = self.word(start, end);
            if listed("class def async", &word) {
                open.push((indent, word != "class", None));
            } else if !in_def && (indent == 0 || body == Some(indent)) {
                self.assignment(start, end);
            }
        }
    }

    /// `NAME = v`, `NAME: T [= v]`, `A = B = v`, `A, B = v`.
    fn assignment(&mut self, start: usize, end: usize) {
        let code = &self.code;
        let mark = |k: usize| code[k] == ':' || (code[k] == '=' && is_assign(code, k));
        let Some(mut at) = top(code, start, end, mark) else {
            return;
        };
        let annotated = code[at] == ':';
        let mut targets = vec![(start, at)];
        if !annotated {
            while let Some(found) = assign(code, at + 1, end) {
                targets.push((at + 1, found));
                at = found;
            }
        }
        for (from, to) in targets {
            for (part, part_end) in pieces(&self.code, from, to, LIST) {
                let (name, at, after) = self.word(part, part_end);
                if at == part
                    && !name.is_empty()
                    && !listed("else try finally except lambda", &name)
                    && next_code(&self.code, after, part_end).is_none()
                {
                    self.push((start, end), at, after, is_public_name(&name));
                }
            }
        }
    }

    /// BSL: the names of `Перем` / `Var` statements outside methods.
    fn bsl(&mut self, spans: &[SymbolSpan]) {
        for (start, end) in pieces(&self.code, 0, self.code.len(), LINES) {
            // `&AtClient Var X`
            let (mut word, mut at, mut after) = self.word(start, end);
            if self.code[start] == '&' {
                (word, at, after) = self.word(ident(&self.code, start + 1, end).1, end);
            }
            let line = self.line(at);
            let inside = |s: &SymbolSpan| s.line_start <= line && line <= s.line_end;
            if !matches!(word.to_lowercase().as_str(), "перем" | "var") || spans.iter().any(inside)
            {
                continue;
            }
            let keyword = self.collapse(at, after);
            for (part, part_end) in pieces(&self.code, after, end, LIST) {
                let (name, at, _) = self.word(part, part_end);
                if !name.is_empty() {
                    let signature = format!("{keyword} {}", self.collapse(part, part_end));
                    let public = signature
                        .split(' ')
                        .any(|w| matches!(w.to_lowercase().as_str(), "экспорт" | "export"));
                    self.add(at, name, signature, public);
                }
            }
        }
    }

    /// Go: top-level `const` / `var` and the direct members of top-level types.
    fn go_file(&mut self) {
        for (start, end) in entries(&self.code, 0, self.code.len(), LINES) {
            let (at, after) = ident(&self.code, start, end);
            let keyword = string(&self.code[at..after]);
            if !matches!(keyword.as_str(), "const" | "var" | "type") {
                continue;
            }
            let group = next_code(&self.code, after, end).filter(|&k| self.code[k] == '(');
            let specs = match group {
                Some(open) => {
                    let close = top(&self.code, open + 1, end, |k| self.code[k] == ')');
                    entries(&self.code, open + 1, close.unwrap_or(end), LINES)
                }
                None => vec![(after, end)],
            };
            for (spec, spec_end) in specs {
                if keyword == "type" {
                    self.go_type(spec, spec_end);
                } else {
                    let from = if group.is_some() { spec } else { at };
                    self.go_names(from, spec, spec_end);
                }
            }
        }
    }

    /// `A, B ...`: every name of the list at `at`, each with a header without the others.
    fn go_names(&mut self, from: usize, mut at: usize, to: usize) {
        let mut names = Vec::new();
        loop {
            let (start, end) = ident(&self.code, at, to);
            if start == end {
                break;
            }
            names.push((start, end));
            match next_code(&self.code, end, to) {
                Some(k) if self.code[k] == ',' => at = k + 1,
                _ => break,
            }
        }
        let (Some(&(first, _)), Some(&(_, last))) = (names.first(), names.last()) else {
            return;
        };
        let cut = self.cut(from, to).max(last);
        for (start, end) in names {
            let mut header = self.text[from..first].to_vec();
            header.extend(&self.text[start..end]);
            header.extend(&self.text[last..cut]);
            let header = one_line(&header);
            let name = string(&self.code[start..end]);
            self.add(start, name, header, self.code[start].is_uppercase());
        }
    }

    /// Fields of `Name struct { .. }` and methods of `Name interface { .. }`.
    fn go_type(&mut self, from: usize, to: usize) {
        let Some((open, close)) = block(&self.code, from, to) else {
            return;
        };
        let head = string(&self.code[from..open - 1]);
        let interface = head.trim_end().ends_with("interface");
        if !interface && !head.trim_end().ends_with("struct") {
            return;
        }
        for (start, end) in entries(&self.code, open, close, LINES) {
            let pointer = self.code.get(start) == Some(&'*');
            let (mut at, mut after) = ident(&self.code, start + usize::from(pointer), end);
            let follows = self.code.get(after).copied().filter(|_| after < end);
            if interface {
                if at < after && follows == Some('(') {
                    self.push((start, end), at, after, self.code[at].is_uppercase());
                }
                continue;
            }
            // An embedded type is named by its last segment: `*pkg.Type[T]`.
            let alone = next_code(&self.code, after, end).is_none();
            if pointer || alone || matches!(follows, Some('.' | '[')) {
                while self.code.get(after) == Some(&'.') {
                    (at, after) = ident(&self.code, after + 1, end);
                }
                if at < after {
                    self.push((start, end), at, after, self.code[at].is_uppercase());
                }
            } else {
                self.go_names(start, at, end);
            }
        }
    }
}

/// Members of `source` outside functions, in file order. `spans` are the adapter's spans of
/// the same source.
pub(crate) fn members(source: &str, ext: &str, spans: &[SymbolSpan]) -> Vec<Member> {
    let ext = ext.trim_start_matches('.').to_ascii_lowercase();
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let (lang, mut flavor) = match ext.as_str() {
        "go" => (Lang::Go, Flavor::brace(&ext)),
        "java" | "cs" => (Lang::Jvm, Flavor::brace(&ext)),
        "kt" | "kts" => (Lang::Kotlin, Flavor::kotlin()),
        "rs" => (Lang::Rust, Flavor::rust()),
        "py" | "pyi" => (Lang::Python, Flavor::python()),
        // Comments and strings of BSL are those of the C family.
        "bsl" | "os" => (Lang::Bsl, Flavor::brace("java")),
        _ if listed(SCRIPT_EXTENSIONS, &ext) => (Lang::Script, Flavor::brace(&ext)),
        _ => return Vec::new(),
    };
    flavor.triple_quotes |= ext == "java";
    let text: Vec<char> = blank(source, flavor, true).chars().collect();
    // A blanked literal is neither a blank nor a name: it ends a line like any value.
    let code: Vec<char> = blank(source, flavor, false)
        .chars()
        .zip(&text)
        .map(|(c, t)| match c {
            ' ' if !t.is_whitespace() => '\0',
            c => c,
        })
        .collect();
    let mut scan = Scan {
        breaks: (0..code.len()).filter(|&k| code[k] == '\n').collect(),
        code,
        text,
        cs: ext == "cs",
        rust: lang == Lang::Rust,
        ambient: false,
        found: Vec::new(),
    };
    let end = scan.code.len();
    match lang {
        Lang::Go => scan.go_file(),
        Lang::Jvm => scan.containers(spans, lang),
        Lang::Kotlin => {
            scan.class_body(0, end, true);
            scan.containers(spans, lang);
        }
        Lang::Rust => {
            scan.rust_items(0, end);
            scan.containers(spans, lang);
        }
        Lang::Script => {
            scan.script(0, end);
            scan.containers(spans, lang);
        }
        Lang::Python => scan.python(),
        Lang::Bsl => scan.bsl(spans),
    }
    scan.found.sort_by_key(|(at, _)| *at);
    scan.found.into_iter().map(|(_, member)| member).collect()
}

#[cfg(test)]
mod tests {
    use super::super::adapter_for_ext;
    use super::*;

    /// `(name, line, header, public)`
    type Expected<'a> = (&'a str, usize, &'a str, bool);

    #[test]
    fn members_of_every_form() {
        let table: &[(&str, &str, &[Expected])] = &[
            // Java
            (
                "java",
                "public class A extends Base implements Y {\n    public static final int LIMIT = 5;\n    private Map<String, Integer> a, b = new HashMap<String, Integer>(), c[];\n    protected String name;\n    int plain = 1;\n    @Column(name = \"x\", tags = {\"y\"})\n    public @Size(max = 2) List<String> items =\n            List.of(\n                    \"a\");\n\n    static { setup(); }\n    public void run() {\n        final int local = 1;\n        call(local);\n    }\n    public static class Inner { public int deep; }\n}\n",
                &[
                    ("LIMIT", 2, "public static final int LIMIT", true),
                    ("a", 3, "private Map<String, Integer> a", false),
                    ("b", 3, "private Map<String, Integer> b", false),
                    ("c", 3, "private Map<String, Integer> c[]", false),
                    ("name", 4, "protected String name", true),
                    ("plain", 5, "int plain", false),
                    ("items", 7, "public @Size(max = 2) List<String> items", true),
                    ("deep", 16, "public int deep", true),
                ],
            ),
            (
                "java",
                "public enum E { RUN, STOP }\n",
                &[("RUN", 1, "RUN", true), ("STOP", 1, "STOP", true)],
            ),
            (
                "java",
                "public enum Color {\n    @Deprecated\n    RED(1) {\n        int code() { return 1; }\n    },\n    GREEN(2);\n\n    private final int code;\n    Color(int code) { this.code = code; }\n}\n",
                &[
                    ("RED", 3, "RED", true),
                    ("GREEN", 6, "GREEN", true),
                    ("code", 8, "private final int code", false),
                ],
            ),
            (
                "java",
                "public interface A extends X {\n    int LIMIT = 5;\n    void run(int a);\n}\n",
                &[("LIMIT", 2, "int LIMIT", false)],
            ),
            (
                "java",
                "public final class A\n        extends Base implements Y {\n}\n",
                &[],
            ),
            // C#
            (
                "cs",
                "public class Foo : A,\n    FooBase\n{\n    public const int Max = 5;\n    public int N { get; set; }\n    public string Name\n    {\n        get;\n    } = \"n\";\n    public int Total => 1;\n    [Obsolete]\n    protected internal event EventHandler Changed;\n    public int this[int i] => i;\n    public int Twice(int x) => x * 2;\n    public delegate void D(int x);\n}\n",
                &[
                    ("Max", 4, "public const int Max", true),
                    ("N", 5, "public int N", true),
                    ("Name", 6, "public string Name", true),
                    ("Total", 10, "public int Total", true),
                    ("Changed", 12, "protected internal event EventHandler Changed", true),
                ],
            ),
            (
                "cs",
                "[Flags]\npublic enum Color\n{\n    Red = 1 << 0,\n    Green = 1 << 1,\n}\npublic struct S\n{\n    int x;\n}\n",
                &[
                    ("Red", 4, "Red", true),
                    ("Green", 5, "Green", true),
                    ("x", 9, "int x", false),
                ],
            ),
            (
                "cs",
                "class A : Base\n{\n    void F()\n    {\n        var local = 1;\n    }\n    [Obsolete]\n    public int B;\n}\n",
                &[("B", 8, "public int B", true)],
            ),
            // Kotlin
            (
                "kt",
                "class A @Inject constructor(val a: Int) : Base<Int>() {\n    fun f() {\n        val local = 1\n    }\n}\nclass Empty\nfun g(x: Int) = x\n",
                &[("a", 1, "val a: Int", true)],
            ),
            (
                "kt",
                "const val LIMIT = 5\nprivate var counter: Int =\n    0\n@Volatile\nvar flag = false\nval String.firstWord: String\n    get() = this\nval <T> List<T>.second: T get() = this[1]\nfun f() {\n    val local = 1\n}\n",
                &[
                    ("LIMIT", 1, "const val LIMIT", true),
                    ("counter", 2, "private var counter: Int", false),
                    ("flag", 5, "var flag", true),
                    ("firstWord", 6, "val String.firstWord: String", true),
                    ("second", 8, "val <T> List<T>.second: T get()", true),
                ],
            ),
            (
                "kt",
                "class A<T : Any>(\n    val items: Map<String, T>,\n    private var size: Int = 1,\n    plain: Int,\n    val cb: () -> String? = { null },\n) : Base(plain) {\n    lateinit var name: String\n    val lazyOne by lazy { 1 }\n    companion object {\n        const val X = 1\n    }\n    fun f() = 3\n}\n",
                &[
                    ("items", 2, "val items: Map<String, T>", true),
                    ("size", 3, "private var size: Int", false),
                    ("cb", 5, "val cb: () -> String?", true),
                    ("name", 7, "lateinit var name: String", true),
                    ("lazyOne", 8, "val lazyOne by lazy", true),
                    ("X", 10, "const val X", true),
                ],
            ),
            (
                "kt",
                "data class P(val a: Int, var b: Int)\ninterface I {\n    val id: Int\n    fun load(): Int\n}\nobject O { val one = 1; val two = 2 }\n",
                &[
                    ("a", 1, "val a: Int", true),
                    ("b", 1, "var b: Int", true),
                    ("id", 3, "val id: Int", true),
                    ("one", 6, "val one", true),
                    ("two", 6, "val two", true),
                ],
            ),
            (
                "kt",
                "enum class State(val code: Int) {\n    IDLE(0),\n    RUNNING(1);\n\n    val label = name\n}\nenum class E { RUN, STOP }\n",
                &[
                    ("code", 1, "val code: Int", true),
                    ("IDLE", 2, "IDLE", true),
                    ("RUNNING", 3, "RUNNING", true),
                    ("label", 5, "val label", true),
                    ("RUN", 7, "RUN", true),
                    ("STOP", 7, "STOP", true),
                ],
            ),
            // Go
            (
                "go",
                "package m\n\nconst (\n\tAlpha = iota\n\tBeta, gamma = 1, 2\n)\n\nvar limit int\n\nconst Max, Min = 9, 0\n\nfunc f() {\n\tvar local = 1\n\tconst other = 2\n}\n",
                &[
                    ("Alpha", 4, "Alpha", true),
                    ("Beta", 5, "Beta", true),
                    ("gamma", 5, "gamma", false),
                    ("limit", 8, "var limit int", false),
                    ("Max", 10, "const Max", true),
                    ("Min", 10, "const Min", true),
                ],
            ),
            (
                "go",
                "package m\n\nvar (\n\tErrA = fmt.Errorf(\n\t\t\"x %s\",\n\t\tBaseName,\n\t)\n\tErrB = errors.New(\"b\")\n\trootCmd = &cli.Command{\n\t\tRunE: run,\n\t}\n\tHandler = func(a int) {\n\t\tvar inner = a\n\t}\n\tverbose bool\n)\n",
                &[
                    ("ErrA", 4, "ErrA", true),
                    ("ErrB", 8, "ErrB", true),
                    ("rootCmd", 9, "rootCmd", false),
                    ("Handler", 12, "Handler", true),
                    ("verbose", 15, "verbose bool", false),
                ],
            ),
            (
                "go",
                "package m\n\ntype S[T any] struct {\n\tName string `json:\"name\"`\n\ta, B int\n\titems [3]T\n\t*sync.Mutex\n\tBase\n\tList[int]\n\tInner struct {\n\t\tDeep int\n\t}\n}\n\ntype I interface {\n\tio.Reader\n\tRun(a int) error\n\tstop()\n}\n\ntype (\n\tP struct{ X, Y int }\n\tID int\n)\n",
                &[
                    ("Name", 4, "Name string `json:\"name\"`", true),
                    ("a", 5, "a int", false),
                    ("B", 5, "B int", true),
                    ("items", 6, "items [3]T", false),
                    ("Mutex", 7, "*sync.Mutex", true),
                    ("Base", 8, "Base", true),
                    ("List", 9, "List[int]", true),
                    ("Inner", 10, "Inner struct", true),
                    ("Run", 17, "Run(a int) error", true),
                    ("stop", 18, "stop()", false),
                    ("X", 22, "X int", true),
                    ("Y", 22, "Y int", true),
                ],
            ),
            // TS / JS
            (
                "ts",
                "export const Limit: number = 5, other = 2;\nconst { a, b: c, ...rest } = load();\nexport let [x, [y]] = pair;\nexport const Run = () => {\n    const local = 1;\n};\nexport namespace Color {\n    export const Red = 1;\n}\ndeclare global {\n    var flag: boolean;\n}\n",
                &[
                    ("Limit", 1, "export const Limit: number", true),
                    ("other", 1, "export const other", true),
                    ("a", 2, "const { a }", false),
                    ("c", 2, "const { c }", false),
                    ("rest", 2, "const { rest }", false),
                    ("x", 3, "export let { x }", true),
                    ("y", 3, "export let { y }", true),
                    ("Run", 4, "export const Run", true),
                    ("Color", 7, "export namespace Color", true),
                    ("Red", 8, "export const Red", true),
                    ("flag", 11, "var flag: boolean", false),
                ],
            ),
            (
                "ts",
                "export { a, b as c } from './m';\nexport * from './n';\nexport * as ns from './o';\nexport default defineThing({\n    x: 1,\n});\nexport = Limit;\nexport import Alias = Color.Red;\nexport type { T }\n    from './t';\n",
                &[
                    ("a", 1, "export { a } from './m'", true),
                    ("c", 1, "export { b as c } from './m'", true),
                    ("", 2, "export * from './n'", true),
                    ("ns", 3, "export * as ns from './o'", true),
                    ("", 4, "export default", true),
                    ("", 7, "export = Limit", true),
                    ("", 8, "export import Alias = Color.Red", true),
                    ("T", 9, "export type { T } from './t'", true),
                ],
            ),
            (
                "js",
                "exports.run = run;\nmodule.exports.Limit = 5;\nmodule.exports = { a, b: x, go() {}, ...rest };\n",
                &[
                    ("run", 1, "exports.run = run", true),
                    ("Limit", 2, "module.exports.Limit", true),
                    ("a", 3, "module.exports = { a }", true),
                    ("b", 3, "module.exports = { b: x }", true),
                    ("go", 3, "module.exports = { go }", true),
                ],
            ),
            (
                "js",
                "const re = /\\(/\nexport const Run = 1\n",
                &[("re", 1, "const re", false), ("Run", 2, "export const Run", true)],
            ),
            (
                "vue",
                "<template>\n  <p>don't stop (</p>\n</template>\n<script>\nexport const Run = 1\n</script>\n",
                &[("Run", 5, "export const Run", true)],
            ),
            (
                "ts",
                "export class A extends Base<{ p: string }> {\n    @Input() name?: string;\n    private size = 1;\n    #secret = 2;\n    static readonly Limit: number = 5\n    handle = () =>\n        value;\n    constructor() { this.x = 1; }\n    get total(): number { return 1; }\n    run<T>(a: T) {}\n}\n",
                &[
                    ("name", 2, "name?: string", true),
                    ("size", 3, "private size", false),
                    ("secret", 4, "#secret", false),
                    ("Limit", 5, "static readonly Limit: number", true),
                    ("handle", 6, "handle", true),
                ],
            ),
            (
                "ts",
                "export interface A {\n    readonly id: string;\n    cb?: () => void,\n    run(a: number): void\n    opts: {\n        deep: Map<string, number>;\n    };\n    [key: string]: unknown;\n}\nexport type U =\n    | { kind: 'a'; left: number }\n    | { kind: 'b' };\nexport const enum E { Red = 1 << 0, Green }\n",
                &[
                    ("id", 2, "readonly id: string", true),
                    ("cb", 3, "cb?: () => void", true),
                    ("run", 4, "run(a: number): void", true),
                    ("opts", 5, "opts:", true),
                    ("deep", 6, "deep: Map<string, number>", true),
                    ("kind", 11, "kind: 'a'", true),
                    ("left", 11, "left: number", true),
                    ("kind", 12, "kind: 'b'", true),
                    ("Red", 13, "Red", true),
                    ("Green", 13, "Green", true),
                ],
            ),
            // Python
            (
                "py",
                "Limit = 5\n_hidden: int = 1\n__all__ = [\n    \"Run\",\n]\nA = B = 0\nC, D = 1, 2\nif A == B:\n    pass\nelse:\n    pass\n\nclass Color(Base):\n    \"\"\"Doc = 1\"\"\"\n\n    Red: int\n    Green = call(x=1)\n\n    def run(self):\n        local = 1\n\n    class Inner:\n        deep = 1\n\nasync def run():\n    local = 2\nLast = lambda x: x\n",
                &[
                    ("Limit", 1, "Limit", true),
                    ("_hidden", 2, "_hidden: int", false),
                    ("__all__", 3, "__all__", true),
                    ("A", 6, "A", true),
                    ("B", 6, "A, B", true),
                    ("C", 7, "C, D", true),
                    ("D", 7, "C, D", true),
                    ("Red", 16, "Red: int", true),
                    ("Green", 17, "Green", true),
                    ("deep", 23, "deep", true),
                    ("Last", 27, "Last", true),
                ],
            ),
            // Rust
            (
                "rs",
                "pub struct A<'a> {\n    /// Doc.\n    #[serde(default)]\n    pub run: u8,\n    pub(crate) map: HashMap<&'a str, u8>,\n    hidden: u8,\n}\npub enum Color {\n    Red = 1 << 0,\n    Green { a: u8, b: u8 },\n    Blue(u8),\n}\nunion N { x: u8 }\n",
                &[
                    ("run", 4, "pub run: u8", true),
                    ("map", 5, "pub(crate) map: HashMap<&'a str, u8>", true),
                    ("hidden", 6, "hidden: u8", false),
                    ("Red", 9, "Red", true),
                    ("Green", 10, "Green { a: u8, b: u8 }", true),
                    ("Blue", 11, "Blue(u8)", true),
                    ("x", 13, "x: u8", false),
                ],
            ),
            (
                "rs",
                "use std::fmt;\npub use dep::Run;\npub use a::{b, c as d, self, e::*};\npub mod m {\n    pub(crate) use super::Limit;\n}\nfn f() {\n    pub use x::Y;\n}\n",
                &[
                    ("Run", 2, "pub use dep::Run", true),
                    ("b", 3, "pub use a::b", true),
                    ("d", 3, "pub use a::c as d", true),
                    ("", 3, "pub use a::self", true),
                    ("", 3, "pub use a::e::*", true),
                    ("Limit", 5, "pub(crate) use super::Limit", true),
                ],
            ),
            // BSL
            (
                "bsl",
                "#Область П\nПерем Кэш Экспорт;\n&НаКлиенте\nVar a,\n    b Export; // Var c\nПроцедура П()\n    Перем Локальная;\nКонецПроцедуры\n",
                &[
                    ("Кэш", 2, "Перем Кэш Экспорт", true),
                    ("a", 4, "Var a", false),
                    ("b", 5, "Var b Export", true),
                ],
            ),
            // A literal at the end of a line does not continue it.
            (
                "kt",
                "const val A = \"x\"\nconst val B = \"y\"\n",
                &[("A", 1, "const val A", true), ("B", 2, "const val B", true)],
            ),
            (
                "go",
                "package p\n\nconst A = `x`\nconst B = 1\n",
                &[("A", 3, "const A", true), ("B", 4, "const B", true)],
            ),
            (
                "ts",
                "export class A {\n  static A = 'x'\n  static B = 'y'\n}\n",
                &[("A", 2, "static A", true), ("B", 3, "static B", true)],
            ),
            (
                "ts",
                "export type T = 'a' | 'b'\n\nexport function f() {\n    return { x: 1 };\n}\n",
                &[],
            ),
            (
                "py",
                "class A:\n    q = \"\"\"\nselect\n\"\"\"\n    size = 1\n",
                &[("q", 2, "q", true), ("size", 5, "size", true)],
            ),
        ];
        for (ext, source, expected) in table {
            let spans = adapter_for_ext(ext)
                .expect("adapter")
                .extract_symbol_spans(source, ext);
            let found = members(source, ext, &spans);
            let found: Vec<Expected> = found
                .iter()
                .filter(|m| m.span.kind != NAMESPACE)
                .map(|m| {
                    assert_eq!(m.span.kind, MEMBER);
                    assert_eq!(m.span.line_start, m.span.line_end);
                    (
                        m.name.as_str(),
                        m.span.line_start,
                        m.span.signature.as_str(),
                        m.span.is_public,
                    )
                })
                .collect();
            assert_eq!(found, *expected, "{ext}: {source:?}");
        }
    }

    #[test]
    fn long_name_lists_stay_linear() {
        let names: Vec<String> = (0..20_000).map(|i| format!("a{i}")).collect();
        let list = names.join(", ");
        for (ext, source) in [
            ("ts", format!("export {{ {list} }} from './m'\n")),
            ("ts", format!("export const {{ {list} }} = load();\n")),
            ("js", format!("export var {list};\n")),
            ("rs", format!("pub use m::{{{list}}};\n")),
            (
                "java",
                format!("public class A {{\n    public int {list};\n}}\n"),
            ),
        ] {
            let adapter = adapter_for_ext(ext).unwrap();
            let found = adapter.public_signatures(&source, ext);
            let total: usize = found.iter().map(String::len).sum();
            assert!(found.len() >= names.len(), "{ext}: {}", found.len());
            assert!(total < 100 * names.len(), "{ext}: {total}");
        }
    }

    #[test]
    fn public_signatures_count_what_is_public() {
        let table: &[(&str, &str, &[&str])] = &[
            // A trailing operator or a `>` on the next line continues the entry.
            ("ts", "export class A {\n  private size = 60 *\n    MINUTE\n}\n", &["export class A"]),
            ("ts", "export class A {\n  private items: Map<\n    Key\n  > = new Map()\n}\n", &["export class A"]),
            ("ts", "export class A {\n  private x = this.a ??\n    fallback\n}\n", &["export class A"]),
            ("go", "package m\nconst (\n\tlimit = 60 *\n\t\tMinute\n)\n", &[]),
            ("kt", "val a: String?\nval b = 1\n", &["val a: String?", "val b"]),
            ("kt", "import a.*\nval b = 1\n", &["val b"]),
            // Namespaces without `export`.
            ("ts", "namespace N {\n  export const a = 1\n  export class B {}\n  export namespace M { export const c = 1 }\n}\n", &[]),
            ("ts", "namespace N { export class A {} }\n", &[]),
            ("ts", "export namespace N {\n  module M {\n    export const a = 1\n  }\n  export const b = 1\n}\n", &["export namespace N", "export const b"]),
            ("ts", "namespace N {\n  export const a = 1\n}\nexport { N }\n", &["namespace N", "namespace N > export const a", "export { N }"]),
            ("ts", "declare module 'x' {\n  export const a: number\n}\n", &["export const a: number"]),
            ("ts", "declare namespace N {\n  export const a: number\n}\n", &["export const a: number"]),
            // The later variants of a union take the visibility of the alias.
            ("ts", "type A =\n  | { a: string }\n  | { b: string }\nexport function g() {}\n", &["export function g()"]),
            ("ts", "type A = { a: string };\nexport { A }\n", &["type A =", "type A = > a: string", "export { A }"]),
            // Java text blocks are literals.
            ("java", "public interface A {\n    String Q = \"\"\"\n        update a; run size;\n        \"\"\";\n}\n", &["public interface A", "public interface A > String Q"]),
            // Quoted names of TS members.
            ("ts", "export interface H {\n  'x-id': string\n}\n", &["export interface H", "export interface H > 'x-id': string"]),
            ("ts", "export class C {\n  static 'a-b' = 1\n}\n", &["export class C", "export class C > static 'a-b'"]),
            ("ts", "export enum E { 'a-b' = 1 }\n", &["export enum E", "export enum E > 'a-b'"]),
            ("js", "module.exports = 'text'\n", &[]),
            // Test-only Rust items.
            ("rs", "#[cfg(test)]\nuse x::Y;\n\npub fn run() {}\n", &["pub fn run()"]),
            ("rs", "#[allow(x)]\n#[cfg(test)]\npub fn a() {}\npub fn run() {}\n", &["pub fn run()"]),
            ("rs", "#[cfg(test)]\n/// Doc\npub struct A;\n#[cfg(test)]\n// note\npub use a::B;\n#[cfg(test)]\n#[allow(\n    dead_code\n)]\npub fn c() {}\n#[cfg(test)] pub struct D;\n#[cfg(all(unix, test))]\npub static E: u8 = 1;\npub struct F {\n    #[cfg(test)]\n    pub g: u8,\n}\npub fn h() {}\n", &["pub struct F", "pub fn h()"]),
            // Inner attributes.
            ("rs", "#![allow(x)]\npub use a::Run;\npub mod m {\n    #![allow(x)]\n    pub use a::Go;\n}\n", &["pub use a::Run", "pub mod m", "pub mod m > pub use a::Go"]),
            // Only the local name of an export is made public.
            ("ts", "const a = 1\nconst b = 2\nexport { a as b }\n", &["const a", "export { a as b }"]),
            ("ts", "const d = 1\nconst a = 2\nexport default a\n", &["const a", "export default a"]),
            ("js", "const walk = 1\nconst run = 2\nexports.run = walk\n", &["const walk", "exports.run = walk"]),
            ("js", "const walk = 1\nconst run = 2\nmodule.exports = { run: walk }\n", &["const walk", "module.exports = { run: walk }"]),
            // Function types keep their arrow.
            ("mts", "export function f(): () => void {}\n", &["export function f(): () => void"]),
        ];
        for (ext, source, expected) in table {
            let adapter = adapter_for_ext(ext).unwrap();
            let found = adapter.public_signatures(source, ext);
            assert_eq!(found, *expected, "{ext}: {source:?}");
        }
    }
}
