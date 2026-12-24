use std::collections::HashSet;

use super::brace::cut_value;
use super::text::{apply_options, blank, blank_comments, strip_annotations, Flavor, LineRules};
use super::{members, merged, public_chains, rust_refs, LanguageAdapter, SymbolSpan};
use crate::analysis::detector::extract_rust_symbols;
use crate::analysis::graph::ExtractedReferences;
use crate::analysis::pack::{
    compress_code, compress_rust_ast, compress_rust_ast_with, CompressOptions,
};

/// Rust via `syn`: public items as symbols, bodies stripped from the compressed view.
pub struct RustAdapter;

impl LanguageAdapter for RustAdapter {
    fn language_id(&self) -> &'static str {
        "rust"
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["rs"]
    }

    fn extract_symbols(&self, source: &str) -> Vec<String> {
        extract_rust_symbols(source, false)
    }

    fn public_signatures(&self, source: &str, ext: &str) -> Vec<String> {
        let code = blank_comments(source, Flavor::rust());
        let mut spans = extract_rust_symbol_spans(&code);
        let found = members(source, ext, &spans);
        for span in &mut spans {
            if matches!(span.kind, "const" | "static") {
                cut_value(&mut span.signature, ext);
            }
        }
        let mut declarations = merged(spans, found);
        hide_test_only(source, &mut declarations);
        public_chains(&declarations)
    }

    fn compress_source(&self, source: &str) -> String {
        compress_rust_ast(source).unwrap_or_else(|| compress_code(source))
    }

    fn compress_with(&self, source: &str, _ext: &str, opts: &CompressOptions) -> String {
        compress_rust_ast_with(source, opts).unwrap_or_else(|| {
            let base = compress_code(source);
            if *opts == CompressOptions::legacy() {
                base
            } else {
                apply_options(&base, opts, &LineRules::c_like())
            }
        })
    }

    fn extract_symbol_spans(&self, source: &str, _ext: &str) -> Vec<SymbolSpan> {
        extract_rust_symbol_spans(source)
    }

    fn extract_references(
        &self,
        source: &str,
        _ext: &str,
        spans: &[SymbolSpan],
    ) -> Option<ExtractedReferences> {
        Some(rust_refs::extract(source, spans))
    }

    fn method_bodies(&self, source: &str) -> Vec<(String, String)> {
        fn walk(items: &[syn::Item], out: &mut Vec<(String, String)>) {
            for item in items {
                match item {
                    syn::Item::Fn(f) => {
                        out.push((f.sig.ident.to_string(), quote::quote!(#f).to_string()))
                    }
                    syn::Item::Impl(imp) => {
                        for it in &imp.items {
                            if let syn::ImplItem::Fn(f) = it {
                                out.push((f.sig.ident.to_string(), quote::quote!(#f).to_string()));
                            }
                        }
                    }
                    syn::Item::Mod(m) => {
                        if let Some((_, inner)) = &m.content {
                            walk(inner, out);
                        }
                    }
                    _ => {}
                }
            }
        }
        let mut out = Vec::new();
        if let Ok(file) = syn::parse_file(source) {
            walk(&file.items, &mut out);
        }
        out
    }
}

/// Hides the declarations compiled for tests only, and so what is inside them: the attributes hold
/// `cfg(test)`, or `test` as a direct operand of `cfg(all(..))`.
fn hide_test_only(source: &str, declarations: &mut [SymbolSpan]) {
    let code = blank(source, Flavor::rust(), false);
    let breaks = code.match_indices('\n').map(|(at, _)| at + 1);
    let starts: Vec<usize> = std::iter::once(0).chain(breaks).collect();
    // The line of what follows the attributes and comments at `at`.
    let item = |at: usize| {
        let rest = strip_annotations(code[at..].trim_start());
        starts.partition_point(|&start| start <= code.len() - rest.len())
    };
    let for_tests = |&(at, _): &(usize, &str)| {
        let attr = code[at..].split(']').next().unwrap_or_default();
        let attr: String = attr.split_whitespace().collect();
        let operand = ["(test,", ",test,", ",test)"];
        let all = attr.starts_with("#[cfg(all(") && operand.iter().any(|o| attr.contains(o));
        attr == "#[cfg(test)" || all
    };
    let found = code.match_indices("#[cfg(").filter(for_tests);
    let test_lines: HashSet<usize> = found.map(|(at, _)| item(at)).collect();
    for d in declarations {
        d.is_public &= !test_lines.contains(&item(starts[d.line_start - 1]));
    }
}

/// Skips a balanced `open ... close` group at the start of `s` (which must start with `open`).
fn skip_group(s: &str, open: char, close: char) -> &str {
    let mut depth = 0i32;
    for (i, c) in s.char_indices() {
        if c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
            if depth == 0 {
                return s[i + 1..].trim_start();
            }
        }
    }
    ""
}

/// Rust item kind and visibility of a masked, trimmed line. Items are recognized at the top
/// level and directly inside `impl` / `trait` / `mod` blocks (never inside function bodies).
fn rust_decl(t: &str, parent: Option<&'static str>) -> Option<(&'static str, bool)> {
    if parent.is_some_and(|p| !matches!(p, "impl" | "trait" | "mod")) {
        return None;
    }
    let mut s = t;
    while s.starts_with("#[") || s.starts_with("#![") {
        s = skip_group(&s[s.find('[')?..], '[', ']');
    }
    let mut public = false;
    if let Some(r) = s.strip_prefix("pub") {
        if r.starts_with(' ') {
            public = true;
            s = r.trim_start();
        } else if r.starts_with('(') {
            public = true;
            s = skip_group(r, '(', ')');
        }
    }
    loop {
        if let Some(r) = s.strip_prefix("const ") {
            let r = r.trim_start();
            if ["fn ", "unsafe ", "async ", "extern "]
                .iter()
                .any(|p| r.starts_with(p))
            {
                s = r;
                continue;
            }
            break;
        }
        if let Some(r) = ["default ", "async ", "unsafe ", "extern "]
            .iter()
            .find_map(|p| s.strip_prefix(p))
        {
            s = r.trim_start();
            continue;
        }
        break;
    }
    let word: String = s
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '!')
        .collect();
    let after = s[word.len()..].chars().next();
    let kind = match word.as_str() {
        "fn" => "fn",
        "struct" => "struct",
        "enum" => "enum",
        "trait" => "trait",
        "mod" => "mod",
        "type" => "type",
        "union" if after == Some(' ') => "union",
        "const" => "const",
        "static" => "static",
        "macro_rules!" => "macro",
        "impl" if matches!(after, Some(' ') | Some('<')) => "impl",
        _ => return None,
    };
    if kind != "macro" && after != Some(' ') && kind != "impl" {
        return None;
    }
    let public = public || matches!(kind, "impl") || parent == Some("trait");
    Some((kind, public))
}

/// Where the header that starts at `from` ends: its first `{` or `;` outside `(` / `[`.
fn header_end(code: &[char], from: usize) -> Option<usize> {
    // Lines a header may take outside brackets, and in total.
    let (mut parens, mut bare, mut total) = (0usize, 0, 0);
    for (at, &c) in code.iter().enumerate().skip(from) {
        match c {
            '(' | '[' => parens += 1,
            ')' | ']' => parens = parens.saturating_sub(1),
            '{' | ';' if parens == 0 => return Some(at),
            '\n' => {
                total += 1;
                bare += usize::from(parens == 0);
                if bare == 40 || total == 400 {
                    break;
                }
            }
            _ => {}
        }
    }
    None
}

/// For every `{` the position of its `}`; `usize::MAX` elsewhere and when it is not closed.
fn closing_braces(code: &[char]) -> Vec<usize> {
    let mut close = vec![usize::MAX; code.len()];
    let mut open = Vec::new();
    for (at, &c) in code.iter().enumerate() {
        match c {
            '{' => open.push(at),
            '}' => {
                if let Some(from) = open.pop() {
                    close[from] = at;
                }
            }
            _ => {}
        }
    }
    close
}

/// Whether the text before a `{` opens an `extern` block.
fn opens_extern(head: &str) -> bool {
    let mut words = strip_annotations(head.trim()).split_whitespace();
    matches!(
        (words.next(), words.next(), words.next()),
        (Some("extern"), None, _) | (Some("unsafe"), Some("extern"), None)
    )
}

/// One pass over the masked source: exact `[line_start-line_end]` of every item, found by
/// lexical `{}` / `;` boundary scanning (no `syn` span locations needed).
pub(crate) fn extract_rust_symbol_spans(source: &str) -> Vec<SymbolSpan> {
    let masked = blank(source, Flavor::rust(), false);
    // Masking keeps every char, so positions are the same in both.
    let code: Vec<char> = masked.chars().collect();
    let text: Vec<char> = source.chars().collect();
    let close = closing_braces(&code);
    let lines: Vec<&str> = source.lines().collect();
    let breaks = code.iter().enumerate().filter(|(_, &c)| c == '\n');
    let starts: Vec<usize> = std::iter::once(0)
        .chain(breaks.map(|(at, _)| at + 1))
        .collect();
    let mut spans = Vec::new();
    // Where the last header ends: what it holds, as a `const` parameter, is no item.
    let mut header_until = 0;
    // The enclosing spans: position of the last char and kind.
    let mut open: Vec<(usize, &'static str)> = Vec::new();
    // For every open `{`, whether it holds items: the body of an `impl`, `trait`, `mod` or
    // `extern` block. `opaque` counts the others.
    let mut braces: Vec<bool> = Vec::new();
    let (mut opaque, mut parens, mut body) = (0usize, 0usize, usize::MAX);
    for (i, line) in masked.split('\n').enumerate() {
        let trimmed = line.trim_end();
        // Whether nothing but blanks is read, and whether a declaration may start here.
        let (mut first, mut item, mut segment) = (true, true, 0);
        for (column, (byte, c)) in trimmed.char_indices().enumerate() {
            let at = starts[i] + column;
            if item && !c.is_whitespace() {
                // In the middle of a line only items of the file, of a module and the like
                // count, not what a body or a macro call holds.
                let anywhere = std::mem::replace(&mut first, false);
                item = false;
                while open.last().is_some_and(|(end, _)| *end < at) {
                    open.pop();
                }
                let parent = open.last().map(|(_, k)| *k);
                let found = (at >= header_until && (anywhere || (opaque == 0 && parens == 0)))
                    .then(|| rust_decl(&trimmed[byte..], parent))
                    .flatten();
                let from = if anywhere { starts[i] } else { at };
                let header = found.and_then(|f| Some((f, header_end(&code, from)?)));
                if let Some(((kind, is_public), sig)) = header {
                    let header: String = text[from..sig].iter().collect();
                    let header = header.split_whitespace().collect::<Vec<_>>().join(" ");
                    let signature = header.trim_end_matches('{').trim().to_string();
                    let end = match code[sig] {
                        '{' => close[sig].min(code.len() - 1),
                        _ => sig,
                    };
                    let last = (starts.partition_point(|&s| s <= end) - 1).max(i);
                    let mut start = i;
                    while anywhere && start > 0 && lines[start - 1].trim().starts_with("#[") {
                        start -= 1;
                    }
                    if !signature.is_empty() {
                        if code[sig] == '{' && matches!(kind, "impl" | "trait" | "mod") {
                            body = sig;
                        }
                        spans.push(SymbolSpan {
                            kind,
                            signature,
                            is_public,
                            line_start: start + 1,
                            line_end: last + 1,
                            columns: (from - starts[i], end.saturating_sub(starts[last])),
                        });
                        open.push((end, kind));
                        // A `}` on the way means a line of a macro call, not a header.
                        if !code[from..sig].contains(&'}') {
                            header_until = sig;
                        }
                    }
                }
            }
            match c {
                '(' | '[' => parens += 1,
                ')' | ']' => parens = parens.saturating_sub(1),
                '{' => {
                    let holds = at == body || opens_extern(&trimmed[segment..byte]);
                    braces.push(holds);
                    opaque += usize::from(!holds);
                }
                '}' => opaque -= usize::from(braces.pop() == Some(false)),
                _ => {}
            }
            if matches!(c, '{' | '}' | ';') {
                (item, segment) = (true, byte + 1);
            }
        }
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_spans_cover_items_impl_methods_and_skip_locals() {
        let src = "use std::fmt;\n\n#[derive(Debug)]\npub struct S {\n    a: u8,\n}\n\nimpl S {\n    pub fn new() -> Self {\n        fn local() {}\n        let s = \"}\";\n        S { a: b'}' }\n    }\n\n    fn hidden<'a>(&self, x: &'a str)\n    where\n        Self: Sized,\n    {\n    }\n}\n\npub(crate) const N: usize = 3;\n";
        let spans = extract_rust_symbol_spans(src);
        let got: Vec<(&str, usize, usize, bool)> = spans
            .iter()
            .map(|s| (s.kind, s.line_start, s.line_end, s.is_public))
            .collect();
        assert_eq!(
            got,
            vec![
                ("struct", 3, 6, true),
                ("impl", 8, 20, true),
                ("fn", 9, 13, true),
                ("fn", 15, 19, false),
                ("const", 22, 22, true),
            ],
            "{spans:?}"
        );
        assert_eq!(
            spans[3].signature,
            "fn hidden<'a>(&self, x: &'a str) where Self: Sized,"
        );
    }

    #[test]
    fn a_multi_line_string_hides_no_following_item() {
        let src = "pub const A: &str = \"\nabc\n\";\npub fn g(size: u8) {}\n";
        let spans = extract_rust_symbol_spans(src);
        let got: Vec<(&str, usize, usize)> = spans
            .iter()
            .map(|s| (s.kind, s.line_start, s.line_end))
            .collect();
        assert_eq!(got, vec![("const", 1, 3), ("fn", 4, 4)], "{spans:?}");
    }

    #[test]
    fn nested_modules_take_linear_time() {
        const DEPTH: usize = 40_000;
        let src = format!("{}{}", "mod m {\n".repeat(DEPTH), "}\n".repeat(DEPTH));
        let started = std::time::Instant::now();
        let spans = extract_rust_symbol_spans(&src);
        assert!(started.elapsed().as_secs() < 5, "{:?}", started.elapsed());
        assert_eq!(spans.len(), DEPTH);
        assert_eq!((spans[0].line_start, spans[0].line_end), (1, 2 * DEPTH));
    }

    #[test]
    fn declarations_in_the_middle_of_a_line_are_found() {
        let src = "impl S { fn go() {} fn on(&self) {} }\nmod x { pub fn go() {} }\nstruct A; impl A { fn f() {} }\n";
        let names: Vec<String> = extract_rust_symbol_spans(src)
            .iter()
            .map(crate::analysis::lang::symbol_name)
            .collect();
        assert_eq!(names, ["S", "go", "on", "x", "go", "A", "A", "f"]);
        let one_line = "pub mod m { pub struct S { pub a: u8 } pub struct T { pub b: u8 } }\n";
        assert_eq!(
            RustAdapter.public_signatures(one_line, "rs"),
            [
                "pub mod m",
                "pub mod m > pub struct S",
                "pub mod m > pub struct S > pub a: u8",
                "pub mod m > pub struct T",
                "pub mod m > pub struct T > pub b: u8",
            ]
        );
        // The attribute marks its whole line, so nothing on it is shown.
        let hidden = "pub mod m { #[cfg(test)] pub fn t() {} pub fn k() {} }\n";
        assert!(RustAdapter.public_signatures(hidden, "rs").is_empty());
    }

    #[test]
    fn bodies_macros_and_types_give_no_symbols_in_the_middle_of_a_line() {
        let src = concat!(
            "fn a() { fn local() {} struct L; }\n",
            "fn b(f: fn(u8) -> u8, x: impl T) -> impl for<'a> Fn(&'a u8) where u8: Copy { loop {} }\n",
            "fn c<const N: usize>(p: *const u8, s: &'static str) { unsafe {} const { } }\n",
            "quote! { fn q() {} impl Q {} }\n",
            "make!(one; fn r() {});\n",
            "macro_rules! m { () => { struct M; fn n() {} }; }\n",
            "const S: &str = \"{ fn s() {} }\"; // ; fn t() {}\n",
            "static V: u8 = { fn u() {} 1 };\n",
        );
        let names: Vec<String> = extract_rust_symbol_spans(src)
            .iter()
            .map(crate::analysis::lang::symbol_name)
            .collect();
        assert_eq!(names, ["a", "b", "c", "m", "S", "V"]);
        let spans = extract_rust_symbol_spans("extern \"C\" { fn w(); }\n");
        assert_eq!(spans.len(), 1, "{spans:?}");
    }

    #[test]
    fn many_methods_take_linear_time() {
        const COUNT: usize = 20_000;
        for between in [" ", "\n"] {
            let methods = format!("fn f(&self) {{ g(); }}{between}").repeat(COUNT);
            let src = format!("impl S {{{between}{methods}}}\n");
            let started = std::time::Instant::now();
            let spans = RustAdapter.extract_symbol_spans(&src, "rs");
            RustAdapter.public_signatures(&src, "rs");
            RustAdapter.extract_references(&src, "rs", &spans);
            assert!(started.elapsed().as_secs() < 10, "{:?}", started.elapsed());
            assert_eq!(spans.len(), COUNT + 1);
        }
    }

    #[test]
    fn a_const_parameter_hides_no_method() {
        let params = "<\n    const L: u8,\n>";
        let src =
            format!("impl{params} S<L> {{\n    pub fn f{params}() {{}}\n    pub fn g() {{}}\n}}\n");
        let names: Vec<String> = extract_rust_symbol_spans(&src)
            .iter()
            .map(crate::analysis::lang::symbol_name)
            .collect();
        assert_eq!(names, ["S", "f", "g"]);
        let call = "delegate! {\n    impl<T>\n}\n\npub struct A {\n}\n";
        let spans = extract_rust_symbol_spans(call);
        assert!(spans.iter().any(|s| s.kind == "struct"), "{spans:?}");
    }
}
