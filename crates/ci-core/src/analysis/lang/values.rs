//! Declaration lines of constants, variables, type aliases and fields, which the adapters do
//! not report as symbol spans.

use super::text::{mask_code, strip_annotations, strip_generics, Flavor};
use super::SymbolSpan;

const FUNCTION_KINDS: &[&str] = &[
    "fn",
    "fun",
    "func",
    "function",
    "method",
    "def",
    "procedure",
    "macro",
];

/// Words of a block header that make the block a type body (or a namespace).
const TYPE_WORDS: &[&str] = &[
    "class",
    "interface",
    "struct",
    "enum",
    "object",
    "trait",
    "impl",
    "namespace",
    "mod",
    "module",
    "record",
    "union",
    "extension",
    "extern",
    "global",
];

const MODIFIERS: &[&str] = &[
    "export",
    "default",
    "declare",
    "public",
    "private",
    "protected",
    "internal",
    "abstract",
    "override",
    "final",
    "lateinit",
    "open",
    "unsafe",
    "async",
    "pub",
];

const KEYWORDS: &[&str] = &[
    "const",
    "let",
    "var",
    "val",
    "static",
    "type",
    "typealias",
    "перем",
];

const FIELD_MODIFIERS: &[&str] = &[
    "public",
    "private",
    "protected",
    "internal",
    "static",
    "final",
    "readonly",
    "const",
    "volatile",
    "transient",
    "virtual",
    "override",
    "abstract",
    "sealed",
    "new",
    "unsafe",
    "extern",
    "partial",
    "required",
];

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// The leading identifier of `s` and what follows it.
fn split_ident(s: &str) -> (&str, &str) {
    s.split_at(s.find(|c| !is_ident_char(c)).unwrap_or(s.len()))
}

/// Whether `name` is in the comma-separated name list `s` starts with (`A, B = 1, 2`).
fn in_name_list(mut s: &str, same: &dyn Fn(&str) -> bool) -> bool {
    loop {
        let (ident, rest) = split_ident(s.trim_start());
        // The last segment of a receiver: `val String.name`.
        if let Some(tail) = rest.strip_prefix('.') {
            s = tail;
            continue;
        }
        if same(ident) {
            return true;
        }
        let rest = rest.trim_start();
        let rest = rest
            .strip_prefix("Экспорт")
            .or_else(|| rest.strip_prefix("Export"))
            .map_or(rest, str::trim_start);
        match rest.strip_prefix(',') {
            Some(tail) if !ident.is_empty() => s = tail,
            _ => return false,
        }
    }
}

/// `const NAME`, `let NAME`, `static mut NAME`, `type NAME`, `Перем NAME`, ...
fn keyword_declaration(line: &str, same: &dyn Fn(&str) -> bool) -> bool {
    let line = strip_generics(line);
    let mut s = line.trim_start();
    loop {
        let (word, rest) = split_ident(s);
        if !MODIFIERS.contains(&word) {
            break;
        }
        // `pub(crate)`
        let rest = match rest.strip_prefix('(') {
            Some(r) => r.split_once(')').map_or(r, |(_, tail)| tail),
            None => rest,
        };
        s = rest.trim_start();
    }
    let (word, mut rest) = split_ident(s);
    if !KEYWORDS.contains(&word.to_lowercase().as_str()) || !rest.starts_with(char::is_whitespace) {
        return false;
    }
    loop {
        let (word, tail) = split_ident(rest.trim_start());
        if !matches!(word, "const" | "val" | "var" | "mut" | "readonly" | "ref") {
            break;
        }
        rest = tail;
    }
    in_name_list(rest, same)
}

/// A Java / C# field or property: `<modifiers> <type> NAME` before `=`, `;`, `{` or `=>`.
fn field_declaration(line: &str, next: &str, same: &dyn Fn(&str) -> bool) -> bool {
    let line = strip_generics(line);
    let mut s = line.trim_start();
    let mut modified = false;
    loop {
        let (word, rest) = split_ident(s);
        if !FIELD_MODIFIERS.contains(&word) {
            break;
        }
        modified = true;
        s = rest.trim_start();
    }
    if !modified {
        return false;
    }
    let mut at = 0;
    while at < s.len() {
        let (ident, rest) = split_ident(&s[at..]);
        if ident.is_empty() {
            at += rest.chars().next().map_or(1, char::len_utf8);
            continue;
        }
        let before = &s[..at];
        let after = rest.trim_start();
        let ends = (after.starts_with('=') && !after.starts_with("=="))
            || after.starts_with([';', '{'])
            || (after.is_empty() && next.starts_with('{'));
        if ends && same(ident) && !before.trim().is_empty() && !before.contains(['(', '=']) {
            return true;
        }
        at += ident.len();
    }
    false
}

/// Python: `NAME =` or `NAME:` at column 0.
fn assignment(line: &str, same: &dyn Fn(&str) -> bool) -> bool {
    let (ident, rest) = split_ident(line);
    let rest = rest.trim_start();
    same(ident) && (rest.starts_with(':') || (rest.starts_with('=') && !rest.starts_with("==")))
}

fn opens_type_body(header: &str) -> bool {
    let mut words = header.split(|c: char| !is_ident_char(c) && c != '.');
    !header.contains("=>")
        && !words
            .clone()
            .any(|w| matches!(w, "fn" | "fun" | "func" | "function"))
        && words.any(|w| TYPE_WORDS.contains(&w))
}

/// 1-based lines of `source` that declare `name` at top level or directly in a type body.
/// BSL names ignore case.
pub(crate) fn value_declarations(
    source: &str,
    ext: &str,
    spans: &[SymbolSpan],
    name: &str,
) -> Vec<usize> {
    let ext = ext.to_ascii_lowercase();
    let bsl = matches!(ext.as_str(), "bsl" | "os");
    let folded = name.to_lowercase();
    let same = |ident: &str| {
        if bsl {
            ident.to_lowercase() == folded
        } else {
            ident == name
        }
    };
    let masked = match ext.as_str() {
        "rs" => mask_code(source, Flavor::rust()),
        "py" | "pyi" => mask_code(source, Flavor::python()),
        "kt" | "kts" => mask_code(source, Flavor::kotlin()),
        // BSL strings and comments never start a line with a keyword.
        "bsl" | "os" => source.lines().map(str::to_string).collect(),
        other => mask_code(source, Flavor::brace(other)),
    };
    let mut out = Vec::new();
    // Open braces (whether each is a type body), open parentheses and the text before `{`.
    let mut blocks: Vec<bool> = Vec::new();
    let mut parens = 0i32;
    let mut header = String::new();
    let mut go_group = false;
    for (i, line) in masked.iter().enumerate() {
        let number = i + 1;
        let code = strip_annotations(line.trim());
        let local = spans.iter().any(|s| {
            FUNCTION_KINDS.contains(&s.kind) && s.line_start <= number && number <= s.line_end
        });
        if !local && blocks.iter().all(|t| *t) {
            let found = match ext.as_str() {
                "py" | "pyi" => blocks.is_empty() && parens == 0 && assignment(line, &same),
                "java" | "cs" => {
                    let next = masked[number..]
                        .iter()
                        .map(|l| l.trim())
                        .find(|l| !l.is_empty());
                    field_declaration(code, next.unwrap_or(""), &same)
                }
                "go" if go_group => parens == 1 && in_name_list(code, &same),
                _ => keyword_declaration(code, &same),
            };
            if found {
                out.push(number);
            }
        }
        if ext == "go" && parens == 0 {
            go_group = code.starts_with("const (") || code.starts_with("var (");
        }
        if bsl {
            continue;
        }
        for c in line.chars() {
            match c {
                '(' | '[' => parens += 1,
                ')' | ']' => parens -= 1,
                '{' => {
                    blocks.push(opens_type_body(&header));
                    header.clear();
                    continue;
                }
                '}' => {
                    blocks.pop();
                    header.clear();
                    continue;
                }
                ';' => {
                    header.clear();
                    continue;
                }
                _ => {}
            }
            header.push(c);
        }
        header.push(' ');
    }
    out
}
