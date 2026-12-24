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

/// A Java / C# field or a C# property: `<modifiers> <type> NAME` before `=`, `;`, `=>` or,
/// for a property, `{`.
fn field_declaration(line: &str, next: &str, cs: bool, same: &dyn Fn(&str) -> bool) -> bool {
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
        let head = before.trim_end();
        // A word before `{` may be a supertype of a declaration.
        let property = cs
            && !head.ends_with([':', ','])
            && !head.ends_with("extends")
            && !head.ends_with("implements")
            && (after.starts_with('{') || (after.is_empty() && next.starts_with('{')));
        let ends = (after.starts_with('=') && !after.starts_with("=="))
            || after.starts_with(';')
            || property;
        let type_declaration = before.split(|c| !is_ident_char(c)).any(|w| {
            matches!(
                w,
                "class" | "interface" | "enum" | "record" | "struct" | "namespace"
            )
        });
        if ends
            && same(ident)
            && !head.is_empty()
            && !type_declaration
            && !before.contains(['(', '=', '{'])
        {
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
    !matches!(ident, "else" | "try" | "finally" | "except" | "lambda")
        && same(ident)
        && (rest.starts_with(':') || (rest.starts_with('=') && !rest.starts_with("==")))
}

/// 1-based lines of `source` outside functions that declare `name`. BSL names ignore case.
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
    // Bracket depth inside a Go `const (` / `var (` group; names are declared at depth 1.
    let mut go_depth = 0usize;
    for (i, line) in masked.iter().enumerate() {
        let number = i + 1;
        let code = strip_annotations(line.trim());
        let local = spans.iter().any(|s| {
            FUNCTION_KINDS.contains(&s.kind) && s.line_start <= number && number <= s.line_end
        });
        let found = !local
            && match ext.as_str() {
                "py" | "pyi" => assignment(line, &same),
                "java" | "cs" => {
                    let next = masked[number..]
                        .iter()
                        .map(|l| l.trim())
                        .find(|l| !l.is_empty());
                    field_declaration(code, next.unwrap_or(""), ext == "cs", &same)
                }
                "go" if go_depth > 0 => go_depth == 1 && in_name_list(code, &same),
                _ => keyword_declaration(code, &same),
            };
        if found {
            out.push(number);
        }
        if ext == "go" && (go_depth > 0 || code.starts_with("const (") || code.starts_with("var ("))
        {
            let count = |brackets: [char; 3]| line.matches(brackets).count();
            go_depth = (go_depth + count(['(', '[', '{'])).saturating_sub(count([')', ']', '}']));
        }
    }
    out
}
