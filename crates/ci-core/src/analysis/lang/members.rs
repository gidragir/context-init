//! Declarations that the adapters do not report as spans: fields, properties, enum
//! variants, constants and variables outside functions.

use super::text::{blank, is_assign, is_ident_char, strip_annotations, strip_generics, Flavor};
use super::SymbolSpan;

/// A public or private declaration that adapters do not report as a span: a field, property,
/// interface member, enum variant, constant, variable, alias or re-export.
pub(crate) struct Member {
    /// Declared name; empty for `export *` and `export default <expression>`.
    pub name: String,
    /// `kind` is `MEMBER`; `signature` is the header without value and body.
    pub span: SymbolSpan,
}

pub(crate) const MEMBER: &str = "member";

const FUNCTION_KINDS: &[&str] = &["fun", "func", "method"];
const CONTAINER_KINDS: &[&str] = &["class", "interface", "object", "enum", "record", "struct"];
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

/// Where an entry of a block ends, besides `;` and a closing `}`.
#[derive(Clone, Copy, Default)]
struct Split {
    comma: bool,
    newline: bool,
    /// `<` / `>` of generics nest like brackets.
    angles: bool,
}

const LINES: Split = Split {
    comma: false,
    newline: true,
    angles: false,
};
const LIST: Split = Split {
    comma: true,
    newline: false,
    angles: true,
};

fn next_code(code: &[char], from: usize, to: usize) -> Option<usize> {
    (from..to).find(|&k| !code[k].is_whitespace())
}

/// The entry that starts at `from`: the end of its text and the start of the next one.
fn entry(code: &[char], from: usize, to: usize, split: Split) -> (usize, usize) {
    let mut open: Vec<char> = Vec::new();
    let mut last = None;
    let angles_only = |open: &[char]| open.iter().all(|&o| o == '<');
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
            '<' if split.angles
                && (is_ident_char(prev) || prev == '.')
                && !matches!(code.get(i + 1), Some('<' | '=')) =>
            {
                open.push(c)
            }
            '>' if open.last() == Some(&'<') && !matches!(prev, '-' | '=') => {
                open.pop();
            }
            ';' if angles_only(&open) => return (i, i + 1),
            ',' if split.comma && open.is_empty() => return (i, i + 1),
            '\n' if split.newline && open.is_empty() => {
                let continues = last.is_none_or(|l| "=,.+|&:(".contains(l))
                    || next_code(code, i, to).is_some_and(|k| ".?:=|&+,)".contains(code[k]));
                if !continues {
                    return (i, i + 1);
                }
            }
            _ => {}
        }
        if !c.is_whitespace() {
            last = Some(c);
        }
    }
    (to, to)
}

/// `(start, end)` of the entries of `from..to`, each without its leading annotations.
fn entries(code: &[char], mut from: usize, to: usize, split: Split) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    while let Some(start) = next_code(code, from, to) {
        let (end, next) = entry(code, start, to, split);
        out.push((skip_annotations(code, start, end), end));
        from = next;
    }
    out
}

fn string(chars: &[char]) -> String {
    chars.iter().collect()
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
fn top(code: &[char], from: usize, to: usize, found: impl Fn(usize) -> bool) -> Option<usize> {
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

/// The block from the first `{` at depth 0 to its matching `}`, without the braces.
fn block(code: &[char], from: usize, to: usize) -> Option<(usize, usize)> {
    let open = top(code, from, to, |k| code[k] == '{')?;
    let close = top(code, open + 1, to, |k| code[k] == '}').unwrap_or(to);
    Some((open + 1, close))
}

/// The two views of one source, equal in length, and the members found so far.
struct Scan {
    /// Comments and literals blanked.
    code: Vec<char>,
    /// Comments blanked, literals kept.
    text: Vec<char>,
    cs: bool,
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

    /// Records the name at `at..end`, declared by the entry that starts at `from`.
    fn push(&mut self, (from, to): (usize, usize), at: usize, end: usize, public: bool) {
        let cut = self.cut(from, to);
        let head = string(&self.text[from..cut]);
        let mut signature = head.split_whitespace().collect::<Vec<_>>().join(" ");
        let name = string(&self.code[at..end]);
        if at >= cut {
            signature = format!("{signature}, {name}");
        }
        let line = 1 + self.breaks.partition_point(|&k| k < at);
        let span = SymbolSpan {
            kind: MEMBER,
            signature,
            is_public: public,
            line_start: line,
            line_end: line,
        };
        self.found.push((at, Member { name, span }));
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
        self.push((from, to), at, at + name.chars().count(), public);
        for (start, end) in entries(&self.code, first + 1, to, LIST) {
            let (at, after) = ident(&self.code, start, end);
            let rest = next_code(&self.code, after, end);
            if at < after && rest.is_none_or(|k| "=[".contains(self.code[k])) {
                self.push((from, to), at, after, public);
            }
        }
    }

    /// Kotlin: `val` / `var`, extension receivers included.
    fn property(&mut self, from: usize, to: usize) {
        let (start, words) = modifiers(&self.code, from, to);
        let (start, end) = ident(&self.code, start, to);
        if !matches!(string(&self.code[start..end]).as_str(), "val" | "var") {
            return;
        }
        let rest = strip_generics(&string(&self.code[end..self.cut(end, to)]));
        let path = rest
            .split(':')
            .next()
            .unwrap_or("")
            .split_whitespace()
            .next();
        let Some(name) = path.and_then(|p| p.rsplit('.').next()) else {
            return;
        };
        let wanted: Vec<char> = name.chars().collect();
        let at = (end..to).find(|&k| {
            self.code[k..to].starts_with(&wanted)
                && !is_ident_char(self.code[k - 1])
                && !self
                    .code
                    .get(k + wanted.len())
                    .is_some_and(|&c| is_ident_char(c))
        });
        if let Some(at) = at {
            let public = !words.iter().any(|w| w == "private");
            self.push((from, to), at, at + wanted.len(), public);
        }
    }

    /// `val` / `var` parameters of a Kotlin primary constructor in the class header `from..to`.
    fn constructor(&mut self, from: usize, to: usize) {
        let code = &self.code;
        let Some(open) = top(code, from, to, |k| matches!(code[k], '(' | '{' | ':')) else {
            return;
        };
        // A `:` inside the type parameters does not end the header.
        let header = string(&code[from..open]);
        if code[open] == ':' && header.matches('<').count() > header.matches('>').count() {
            let Some(open) = (open..to).find(|&k| code[k] == '(') else {
                return;
            };
            return self.constructor(open, to);
        }
        if code[open] != '(' {
            return;
        }
        let close = top(code, open + 1, to, |k| code[k] == ')').unwrap_or(to);
        for (start, end) in entries(&self.code, open + 1, close, LIST) {
            self.property(start, end);
        }
    }

    /// Entries of a class-like block or of a Kotlin file.
    fn class_body(&mut self, from: usize, to: usize, kotlin: bool) {
        let split = if kotlin { LINES } else { Split::default() };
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
        let split = Split {
            comma: true,
            ..Split::default()
        };
        while let Some(start) = next_code(&self.code, from, to) {
            let (end, next) = entry(&self.code, start, to, split);
            let (at, after) = ident(&self.code, skip_annotations(&self.code, start, end), end);
            if at < after {
                self.push((at, after), at, after, true);
            }
            from = next;
            if self.code.get(end) == Some(&';') {
                return self.class_body(from, to, kotlin);
            }
        }
    }

    /// Java, C# and Kotlin: the blocks of the container spans outside functions.
    fn containers(&mut self, spans: &[SymbolSpan], kotlin: bool) {
        // Where the 0-based `line` starts.
        let offset = |scan: &Self, line: usize| match line {
            0 => 0,
            _ => scan.breaks.get(line - 1).map_or(scan.code.len(), |k| k + 1),
        };
        for span in spans.iter().filter(|s| CONTAINER_KINDS.contains(&s.kind)) {
            let local = spans.iter().any(|f| {
                FUNCTION_KINDS.contains(&f.kind)
                    && f.line_start <= span.line_start
                    && span.line_end <= f.line_end
                    && (f.line_start, f.line_end) != (span.line_start, span.line_end)
            });
            if local {
                continue;
            }
            let (from, to) = (
                offset(self, span.line_start - 1),
                offset(self, span.line_end),
            );
            let is_enum = span
                .signature
                .split(|c| !is_ident_char(c))
                .any(|w| w == "enum");
            if kotlin && span.kind == "class" {
                let class =
                    (from..to).find(|&k| self.code[k..to].starts_with(&['c', 'l', 'a', 's', 's']));
                if let Some(class) = class {
                    self.constructor(class, to);
                }
            }
            match block(&self.code, from, to) {
                Some((from, to)) if is_enum => self.enum_body(from, to, kotlin),
                Some((from, to)) => self.class_body(from, to, kotlin),
                None => {}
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

    /// `A, B ...`: every name of the list at `at`.
    fn go_names(&mut self, from: usize, mut at: usize, to: usize) {
        loop {
            let (start, end) = ident(&self.code, at, to);
            if start == end {
                return;
            }
            self.go_push((from, to), start, end);
            match next_code(&self.code, end, to) {
                Some(k) if self.code[k] == ',' => at = k + 1,
                _ => return,
            }
        }
    }

    fn go_push(&mut self, entry: (usize, usize), at: usize, end: usize) {
        self.push(entry, at, end, self.code[at].is_uppercase());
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
                    self.go_push((start, end), at, after);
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
                    self.go_push((start, end), at, after);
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
    let flavor = match ext.as_str() {
        "kt" | "kts" => Flavor::kotlin(),
        "java" | "cs" | "go" => Flavor::brace(&ext),
        _ => return Vec::new(),
    };
    let code: Vec<char> = blank(source, flavor, false).chars().collect();
    let mut scan = Scan {
        breaks: (0..code.len()).filter(|&k| code[k] == '\n').collect(),
        code,
        text: blank(source, flavor, true).chars().collect(),
        cs: ext == "cs",
        found: Vec::new(),
    };
    match ext.as_str() {
        "go" => scan.go_file(),
        "java" | "cs" => scan.containers(spans, false),
        _ => {
            scan.class_body(0, scan.code.len(), true);
            scan.containers(spans, true);
        }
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
                    ("a", 3, "private Map<String, Integer> a, b", false),
                    ("b", 3, "private Map<String, Integer> a, b", false),
                    ("c", 3, "private Map<String, Integer> a, b, c", false),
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
                    ("Beta", 5, "Beta, gamma", true),
                    ("gamma", 5, "Beta, gamma", false),
                    ("limit", 8, "var limit int", false),
                    ("Max", 10, "const Max, Min", true),
                    ("Min", 10, "const Max, Min", true),
                ],
            ),
            (
                "go",
                "package m\n\nvar (\n\tErrA = fmt.Errorf(\n\t\t\"x %s\",\n\t\tBaseName,\n\t)\n\tErrB = errors.New(\"b\")\n\trootCmd = &cobra.Command{\n\t\tRunE: run,\n\t}\n\tHandler = func(a int) {\n\t\tvar inner = a\n\t}\n\tverbose bool\n)\n",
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
                    ("a", 5, "a, B int", false),
                    ("B", 5, "a, B int", true),
                    ("items", 6, "items [3]T", false),
                    ("Mutex", 7, "*sync.Mutex", true),
                    ("Base", 8, "Base", true),
                    ("List", 9, "List[int]", true),
                    ("Inner", 10, "Inner struct", true),
                    ("Run", 17, "Run(a int) error", true),
                    ("stop", 18, "stop()", false),
                    ("X", 22, "X, Y int", true),
                    ("Y", 22, "X, Y int", true),
                ],
            ),
        ];
        for (ext, source, expected) in table {
            let spans = adapter_for_ext(ext)
                .expect("adapter")
                .extract_symbol_spans(source, ext);
            let found = members(source, ext, &spans);
            let found: Vec<Expected> = found
                .iter()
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
}
