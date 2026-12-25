//! What a shell command an agent is about to run does with files, as far as that
//! can be told without running it.

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ShellOp {
    /// `cwd` comes from the `cd`s before the read; `whole` means the agent gets
    /// the entire file back.
    Read {
        path: String,
        cwd: Option<String>,
        whole: bool,
    },
    Search,
    Navigation,
}

/// `None` — the command could not be understood reliably, so nothing about it
/// should be assumed.
pub(super) fn parse_shell(command: &str) -> Option<Vec<ShellOp>> {
    let tokens = tokenize(command)?;
    let mut ops = Vec::new();
    let mut cwd: Option<String> = None;
    for pipeline in tokens.split(|t| matches!(t, Token::Next)) {
        let stages: Vec<&[Token]> = pipeline.split(|t| matches!(t, Token::Pipe)).collect();
        let piped = stages.len() > 1;
        let redirected = pipeline.iter().any(|t| matches!(t, Token::StdoutRedirect));
        let mut found = Vec::new();
        for (position, stage) in stages.iter().enumerate() {
            let words: Vec<&Word> = stage
                .iter()
                .filter_map(|t| match t {
                    Token::Word(w) => Some(w),
                    _ => None,
                })
                .collect();
            let Some((name, args)) = command_of(&words) else {
                continue;
            };
            if position > 0 {
                // A filter only narrows what the first stage printed.
                if !is_filter(name, args) {
                    return None;
                }
            } else if name == "cd" {
                if !piped {
                    cwd = Some(change_dir(cwd.as_deref(), args)?);
                }
            } else {
                classify(name, args, cwd.as_deref(), &mut found)?;
            }
        }
        for mut op in found {
            if let ShellOp::Read { whole, .. } = &mut op {
                if redirected {
                    continue;
                }
                *whole &= !piped;
            }
            ops.push(op);
        }
    }
    Some(ops)
}

struct Word {
    text: String,
    /// Holds an unquoted glob, brace or `~`: not the name the shell will open.
    expands: bool,
}

enum Token {
    Word(Word),
    Pipe,
    /// `;`, `&&`, `||` or a newline.
    Next,
    /// Output goes to a file instead of back to the agent.
    StdoutRedirect,
}

/// Splits into words and operators. Substitutions, heredocs, subshells,
/// background jobs and unbalanced quotes give `None`.
fn tokenize(command: &str) -> Option<Vec<Token>> {
    let mut tokens = Vec::new();
    let mut chars = command.chars().peekable();
    let mut word: Option<Word> = None;
    // The next word is the target of a redirect, not an argument.
    let mut redirect_target = false;

    macro_rules! end_word {
        () => {
            if let Some(w) = word.take() {
                if redirect_target {
                    redirect_target = false;
                } else {
                    tokens.push(Token::Word(w));
                }
            }
        };
    }
    fn current(word: &mut Option<Word>) -> &mut Word {
        word.get_or_insert_with(|| Word {
            text: String::new(),
            expands: false,
        })
    }

    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' | '\r' => end_word!(),
            '\n' | ';' => {
                end_word!();
                tokens.push(Token::Next);
            }
            '|' => {
                end_word!();
                if chars.next_if_eq(&'|').is_some() {
                    tokens.push(Token::Next);
                } else {
                    chars.next_if_eq(&'&');
                    tokens.push(Token::Pipe);
                }
            }
            '&' => {
                end_word!();
                if chars.next_if_eq(&'&').is_some() {
                    tokens.push(Token::Next);
                } else if chars.next_if_eq(&'>').is_some() {
                    chars.next_if_eq(&'>');
                    tokens.push(Token::StdoutRedirect);
                    redirect_target = true;
                } else {
                    return None;
                }
            }
            '>' => {
                // `2>` redirects a stream the file content does not use.
                let fd = match &word {
                    Some(w) if w.text.chars().all(|c| c.is_ascii_digit()) => {
                        word.take().map(|w| w.text)
                    }
                    _ => {
                        end_word!();
                        None
                    }
                };
                chars.next_if_eq(&'>');
                let duplicate = chars.next_if_eq(&'&').is_some()
                    && chars
                        .peek()
                        .is_some_and(|c| c.is_ascii_digit() || *c == '-');
                if duplicate {
                    // `2>&1`, `>&2`: both streams still reach the agent.
                    while chars.next_if(|c| c.is_ascii_digit() || *c == '-').is_some() {}
                } else {
                    // `>file`, and `>&file`, which redirects both streams.
                    if matches!(fd.as_deref(), None | Some("1")) {
                        tokens.push(Token::StdoutRedirect);
                    }
                    redirect_target = true;
                }
            }
            '<' | '(' | ')' | '`' | '$' => return None,
            '#' if word.is_none() => while chars.next_if(|&c| c != '\n').is_some() {},
            '\\' => match chars.next() {
                Some('\n') => {}
                Some(escaped) => current(&mut word).text.push(escaped),
                None => return None,
            },
            '\'' => {
                let w = current(&mut word);
                loop {
                    match chars.next()? {
                        '\'' => break,
                        inner => w.text.push(inner),
                    }
                }
            }
            '"' => {
                let w = current(&mut word);
                loop {
                    match chars.next()? {
                        '"' => break,
                        '$' | '`' => return None,
                        '\\' => {
                            let next = chars.next()?;
                            if !matches!(next, '"' | '\\' | '$' | '`' | '\n') {
                                w.text.push('\\');
                            }
                            if next != '\n' {
                                w.text.push(next);
                            }
                        }
                        inner => w.text.push(inner),
                    }
                }
            }
            other => {
                let w = current(&mut word);
                if matches!(other, '*' | '?' | '[' | '{') || (other == '~' && w.text.is_empty()) {
                    w.expands = true;
                }
                w.text.push(other);
            }
        }
    }
    if let Some(last) = word.filter(|_| !redirect_target) {
        tokens.push(Token::Word(last));
    }
    Some(tokens)
}

/// The program a stage runs and its arguments, past `VAR=x` and `rtk [proxy]`.
fn command_of<'a>(words: &'a [&'a Word]) -> Option<(&'a str, &'a [&'a Word])> {
    let mut words = words;
    while words.first().is_some_and(|w| is_assignment(&w.text)) {
        words = &words[1..];
    }
    let mut through_rtk = false;
    if words.first().is_some_and(|w| basename(&w.text) == "rtk") {
        through_rtk = true;
        words = &words[1..];
        if words.first().is_some_and(|w| w.text == "proxy") {
            through_rtk = false;
            words = &words[1..];
        }
    }
    let (first, args) = words.split_first()?;
    let name = basename(&first.text);
    // `rtk read` prints a file; a bare `read` is the shell builtin.
    let name = if name == "read" && through_rtk {
        "rtk-read"
    } else {
        name
    };
    Some((name, args))
}

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(key, _)| {
        !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn is_filter(name: &str, args: &[&Word]) -> bool {
    matches!(name, "head" | "tail" | "rg" | "grep")
        || (name == "sed" && args.iter().any(|a| a.text == "-n"))
}

fn change_dir(current: Option<&str>, args: &[&Word]) -> Option<String> {
    let [target] = args else {
        return None;
    };
    if target.expands || target.text.starts_with('-') {
        return None;
    }
    Some(match current {
        Some(base) if !target.text.starts_with('/') => format!("{base}/{}", target.text),
        _ => target.text.clone(),
    })
}

fn classify(name: &str, args: &[&Word], cwd: Option<&str>, ops: &mut Vec<ShellOp>) -> Option<()> {
    match name {
        // Groups and the directory stack change what later words mean.
        "for" | "while" | "until" | "if" | "case" | "do" | "then" | "function" | "{" | "}"
        | "pushd" | "popd" | "builtin" => return None,
        "command" if args.first().is_some_and(|a| a.text == "cd") => return None,
        "cat" => push_reads(args, &[], |_| false, true, cwd, ops)?,
        "bat" | "batcat" => push_reads(
            args,
            &[
                "-l",
                "--language",
                "-H",
                "--highlight-line",
                "--style",
                "--color",
                "--theme",
                "--paging",
                "--decorations",
                "--wrap",
                "--tabs",
                "--terminal-width",
                "-r",
                "--line-range",
            ],
            // `r` anywhere in a cluster of short flags: `-r1:5`, `-pr`.
            |flag| {
                flag.starts_with("--line-range") || (!flag.starts_with("--") && flag.contains('r'))
            },
            true,
            cwd,
            ops,
        )?,
        "rtk-read" => push_reads(
            args,
            &[
                "-l",
                "--level",
                "-m",
                "--max-lines",
                "--head-lines",
                "--tail-lines",
            ],
            |flag| {
                ["-m", "--max-lines", "--head-lines", "--tail-lines"]
                    .iter()
                    .any(|p| flag.starts_with(p))
            },
            true,
            cwd,
            ops,
        )?,
        "head" | "tail" => push_reads(
            args,
            &["-n", "-c", "--lines", "--bytes"],
            |_| false,
            false,
            cwd,
            ops,
        )?,
        "sed" => {
            let quiet = args.iter().any(|a| a.text == "-n");
            let in_place = args.iter().any(|a| a.text.starts_with("-i"));
            if quiet && !in_place {
                // The script is the first operand unless `-e`/`-f` gave it.
                let explicit = args.iter().any(|a| a.text == "-e" || a.text == "-f");
                let files = operands(args, &["-e", "-f"]).0;
                for file in files.into_iter().skip(usize::from(!explicit)) {
                    ops.push(read_op(file, cwd, false)?);
                }
            }
        }
        "rg" | "grep" => ops.push(ShellOp::Search),
        "git" if args.first().is_some_and(|a| a.text == "grep") => ops.push(ShellOp::Search),
        "context-init"
            if args.first().is_some_and(|a| {
                matches!(a.text.as_str(), "pack" | "search" | "graph" | "subsystems")
            }) =>
        {
            ops.push(ShellOp::Navigation)
        }
        _ => {}
    }
    Some(())
}

/// Non-flag arguments, and every flag seen. `valued` flags take the next word.
fn operands<'a>(args: &[&'a Word], valued: &[&str]) -> (Vec<&'a Word>, Vec<&'a str>) {
    let mut files = Vec::new();
    let mut flags = Vec::new();
    let mut only_files = false;
    let mut rest = args.iter();
    while let Some(&arg) = rest.next() {
        let text = arg.text.as_str();
        if only_files || !text.starts_with('-') || text == "-" {
            if text != "-" {
                files.push(arg);
            }
        } else if text == "--" {
            only_files = true;
        } else {
            flags.push(text);
            // In a cluster like `-pr` the last letter is the one taking a value.
            let last_short = (text.is_ascii() && !text.starts_with("--") && text.len() > 2)
                .then(|| format!("-{}", &text[text.len() - 1..]));
            let takes_value = valued.contains(&text)
                || last_short.is_some_and(|f| f == "-r" && valued.contains(&f.as_str()));
            if takes_value {
                rest.next();
            }
        }
    }
    (files, flags)
}

fn push_reads(
    args: &[&Word],
    valued: &[&str],
    limits: impl Fn(&str) -> bool,
    whole: bool,
    cwd: Option<&str>,
    ops: &mut Vec<ShellOp>,
) -> Option<()> {
    let (files, flags) = operands(args, valued);
    let whole = whole && !flags.iter().any(|f| limits(f));
    for file in files {
        ops.push(read_op(file, cwd, whole)?);
    }
    Some(())
}

fn read_op(file: &Word, cwd: Option<&str>, whole: bool) -> Option<ShellOp> {
    (!file.expands).then(|| ShellOp::Read {
        path: file.text.clone(),
        cwd: cwd.map(str::to_string),
        whole,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(path: &str, cwd: Option<&str>, whole: bool) -> ShellOp {
        ShellOp::Read {
            path: path.to_string(),
            cwd: cwd.map(str::to_string),
            whole,
        }
    }

    fn check(cases: &[(&str, Option<Vec<ShellOp>>)]) {
        for (command, expected) in cases {
            assert_eq!(&parse_shell(command), expected, "{command}");
        }
    }

    #[test]
    fn shell_whole_reads() {
        let one = || Some(vec![read("a.rs", None, true)]);
        check(&[
            ("cat a.rs", one()),
            ("cat -n a.rs", one()),
            ("/bin/cat a.rs", one()),
            ("bat a.rs", one()),
            ("bat --style plain a.rs", one()),
            ("rtk cat a.rs", one()),
            ("rtk proxy cat a.rs", one()),
            ("rtk read a.rs", one()),
            ("rtk read -n a.rs", one()),
            ("LC_ALL=C cat a.rs", one()),
            ("cat a.rs 2>/dev/null", one()),
            ("cat a.rs 2>&1", one()),
            ("cat a.rs # the whole thing", one()),
            (
                "cat a.rs b.rs",
                Some(vec![read("a.rs", None, true), read("b.rs", None, true)]),
            ),
        ]);
    }

    #[test]
    fn shell_reads_keep_the_directory_of_cd() {
        let in_src = || Some(vec![read("a.rs", Some("src"), true)]);
        check(&[
            ("cd src && cat a.rs", in_src()),
            ("cd src; cat a.rs", in_src()),
            ("cd src\ncat a.rs", in_src()),
            (
                "cd a && cd b && cat c.rs",
                Some(vec![read("c.rs", Some("a/b"), true)]),
            ),
            (
                "cd a && cd /x && cat c.rs",
                Some(vec![read("c.rs", Some("/x"), true)]),
            ),
        ]);
    }

    #[test]
    fn shell_quoted_paths() {
        let spaced = || Some(vec![read("my file.rs", None, true)]);
        check(&[
            ("cat 'my file.rs'", spaced()),
            (r#"cat "my file.rs""#, spaced()),
            (r"cat my\ file.rs", spaced()),
            ("cat '[id].ts'", Some(vec![read("[id].ts", None, true)])),
            (r#"cat "it's.rs""#, Some(vec![read("it's.rs", None, true)])),
        ]);
    }

    #[test]
    fn shell_partial_reads() {
        let part = || Some(vec![read("a.rs", None, false)]);
        check(&[
            ("sed -n '10,40p' a.rs", part()),
            ("head -50 a.rs", part()),
            ("head -n 50 a.rs", part()),
            ("tail -n 5 a.rs", part()),
            ("bat -r 1:50 a.rs", part()),
            ("bat --line-range=1:50 a.rs", part()),
            ("rtk read --head-lines 50 a.rs", part()),
            ("rtk read -m 80 a.rs", part()),
            ("cat a.rs | head -20", part()),
            ("cat a.rs | tail", part()),
            ("cat a.rs | rg x", part()),
            ("cat a.rs | grep x", part()),
            ("cat a.rs | sed -n 1,5p", part()),
            ("cat a.rs | rtk rg x", part()),
        ]);
    }

    #[test]
    fn shell_searches_and_navigation() {
        let search = || Some(vec![ShellOp::Search]);
        let navigation = || Some(vec![ShellOp::Navigation]);
        check(&[
            ("rg foo src", search()),
            ("rtk rg foo", search()),
            ("grep -rn foo .", search()),
            ("git grep foo", search()),
            ("rg foo | head", search()),
            ("rg foo src/*.rs", search()),
            ("context-init pack x --toc", navigation()),
            (r#"rtk context-init search "a b""#, navigation()),
            ("context-init graph f", navigation()),
            ("context-init subsystems", navigation()),
        ]);
    }

    #[test]
    fn shell_commands_that_read_nothing() {
        let nothing = || Some(Vec::new());
        check(&[
            ("context-init update .", nothing()),
            ("rm -rf ./x", nothing()),
            ("cargo test", nothing()),
            ("cargo test 2>&1 | tail -20", nothing()),
            ("sed -i s/a/b/ a.rs", nothing()),
            ("cat a.rs > b.rs", nothing()),
            ("cat a.rs >> b.rs", nothing()),
            ("cat a.rs | head > b.rs", nothing()),
            ("", nothing()),
        ]);
    }

    #[test]
    fn shell_reads_that_never_reach_the_agent_are_not_whole() {
        for command in [
            "{ echo hi; cat a.rs; } | head -20",
            "{ echo hi; cat a.rs; } > out.txt",
            "{ cd src; cat a.rs; }",
            "pushd src && cat a.rs",
            "popd && cat a.rs",
            "builtin cd src && cat a.rs",
            "command cd src && cat a.rs",
        ] {
            assert_eq!(parse_shell(command), None, "{command}");
        }
        let part = || Some(vec![read("a.rs", None, false)]);
        check(&[
            ("bat -pr 1:50 a.rs", part()),
            ("bat -nr 10:20 a.rs", part()),
            ("cat a.rs >&out.txt", Some(Vec::new())),
            ("cat a.rs >& out.txt", Some(Vec::new())),
            ("cat a.rs >&2", Some(vec![read("a.rs", None, true)])),
        ]);
    }

    #[test]
    fn shell_commands_it_cannot_tell_about() {
        for command in [
            "cat $F",
            r#"cat "$F""#,
            "cat $(ls)",
            "cat `ls`",
            "cat <<EOF",
            "cat < a.rs",
            "cat a.rs | python3 x.py",
            "for f in *; do cat $f; done",
            "cat 'a.rs",
            "cat *.rs",
            "cat a{1,2}.rs",
            "cat ~/a.rs",
            "(cd x && cat a.rs)",
            "cat a.rs &",
            "cd && cat a.rs",
            "cd - && cat a.rs",
        ] {
            assert_eq!(parse_shell(command), None, "{command}");
        }
    }
}
