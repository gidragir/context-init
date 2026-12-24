//! `pack`: compressed AI context for a subsystem (built-in AST packer or repomix).

use anyhow::{bail, Context, Result};
use clap::Args;
use colored::Colorize;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use ci_core::analysis::detector::count_tokens;
use ci_core::analysis::pack::{
    pack_files_with, pack_subsystem_with, CompressOptions, PackMode, PackRequest, PackStyle,
    PackedSubsystems,
};
use ci_core::analysis::subsystems::subsystem_tokens_cached;
use ci_core::config::is_binary_available;
use ci_core::storage::{L0Index, SubsystemInfo};
use ci_mcp::pagination::{compute_query_hash, decode_cursor, encode_cursor, CursorData};

use super::{telemetry_scope, GlobalArgs};

/// Prefix of a page degraded to the compact style.
const AUTO_COMPACT_PREFIX: &str = "[auto-compressed: exceeded budget -> compact]";
/// Prefix of a page degraded to the table of contents.
const AUTO_TOC_PREFIX: &str = "[auto-toc: drill down via --files <f> --no-compress]";
/// Lines per page of `--files` when no budget is given: agent harnesses cut long command
/// output in the middle, a page ends with a hint how to continue.
const DEFAULT_FILES_MAX_LINES: usize = 400;

#[derive(Args, Debug, Clone)]
pub struct PackArgs {
    /// Subsystem id from the L0 index, or `all`
    pub subsystem_id: String,
    /// Project directory
    #[arg(default_value = ".")]
    pub path: PathBuf,
    /// Output file (default: stdout, also selected by `-`)
    #[arg(short, long)]
    pub output: Option<PathBuf>,
    /// Compress (strip Rust function bodies, normalize whitespace) [default]
    #[arg(long, conflicts_with = "no_compress")]
    pub compress: bool,
    /// Keep full source text
    #[arg(long)]
    pub no_compress: bool,
    /// Use the external `repomix` tool instead of the built-in packer
    #[arg(long)]
    pub repomix: bool,
    /// Output format: compact, xml or markdown
    #[arg(long, default_value = "compact")]
    pub style: String,
    /// Only pack files matching these globs / short file names (repeatable or comma-separated)
    #[arg(long = "files", alias = "filter", value_delimiter = ',')]
    pub files: Vec<String>,
    /// Only pack these symbols (repeatable or comma-separated)
    #[arg(long, value_delimiter = ',')]
    pub symbols: Vec<String>,
    /// Pack mode: full, compressed or toc (overrides --compress/--no-compress)
    #[arg(long)]
    pub mode: Option<String>,
    /// Table of contents only (same as `--mode toc`)
    #[arg(long)]
    pub toc: bool,
    /// Signatures with line spans only (alias of `--toc`)
    #[arg(long)]
    pub signatures_only: bool,
    /// Keep only public items
    #[arg(long)]
    pub public_only: bool,
    /// Keep `use`/import lines in the compact style
    #[arg(long)]
    pub keep_imports: bool,
    /// Keep test code in the compact style
    #[arg(long)]
    pub include_tests: bool,
    /// Output line budget: degrade full -> compact -> toc, then paginate. `--files` printed to
    /// stdout is paginated by 400 lines by default; 0 lifts the limit
    #[arg(long)]
    pub max_lines: Option<usize>,
    /// Output token budget: degrade full -> compact -> toc, then paginate
    #[arg(long)]
    pub max_tokens: Option<usize>,
    /// Continue a paginated output (`cur_...` from the previous page hint)
    #[arg(long)]
    pub cursor: Option<String>,
}

/// Maps a built-in pack style to the style name understood by `repomix`.
fn repomix_style(style: PackStyle) -> &'static str {
    match style {
        PackStyle::Compact => "plain",
        PackStyle::Markdown => "markdown",
        PackStyle::Xml => "xml",
    }
}

/// Compression options for a style/mode pair, adjusted by the user flags.
fn compress_options(style: PackStyle, mode: PackMode, args: &PackArgs) -> CompressOptions {
    let mut opts = CompressOptions::for_style_and_mode(style, mode);
    if args.public_only {
        opts.public_only = true;
    }
    if args.keep_imports {
        opts.strip_imports = false;
    }
    if args.include_tests {
        opts.exclude_tests = false;
    }
    opts
}

/// One rung of the degradation ladder: what to render and the note prepended to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BudgetLevel {
    pub style: PackStyle,
    pub mode: PackMode,
    pub options: CompressOptions,
    pub prefix: Option<&'static str>,
}

/// Output budget for stdout (`None` = unlimited).
#[derive(Debug, Clone, Copy, Default)]
pub struct CliBudget<'a> {
    pub max_lines: Option<usize>,
    pub max_tokens: Option<usize>,
    pub cursor: Option<&'a str>,
}

impl CliBudget<'_> {
    fn is_active(&self) -> bool {
        self.max_lines.is_some() || self.max_tokens.is_some() || self.cursor.is_some()
    }

    fn fits(&self, text: &str) -> bool {
        self.max_lines.is_none_or(|m| text.lines().count() <= m)
            && self.max_tokens.is_none_or(|m| count_tokens(text) <= m)
    }
}

/// Applies the `full -> compact -> toc -> paginate` ladder.
///
/// Renders `levels` in order and stops at the first one that fits the budget; when none fits
/// (or a cursor is given) the last rendered text is paginated line by line. `query` binds
/// cursors to the request parameters.
pub fn apply_cli_budget(
    levels: &[BudgetLevel],
    budget: &CliBudget<'_>,
    query: &[&str],
    render: &mut dyn FnMut(&BudgetLevel) -> Result<String>,
) -> Result<String> {
    let mut text = String::new();
    for level in levels {
        let body = render(level)?;
        text = match level.prefix {
            Some(p) => format!("{p}\n{body}"),
            None => body,
        };
        if budget.fits(&text) {
            break;
        }
    }
    if budget.cursor.is_none() && budget.fits(&text) {
        return Ok(text);
    }
    paginate_lines(&text, budget, compute_query_hash(query, &text))
}

/// Opening fence line if `text` ends inside a ```` ``` ```` code block.
fn open_fence(text: &str) -> Option<&str> {
    let mut open: Option<&str> = None;
    for line in text.lines() {
        let t = line.trim_start();
        if !t.starts_with("```") {
            continue;
        }
        match open {
            None => open = Some(line),
            Some(o) => {
                let ticks = o.trim_start().chars().take_while(|&c| c == '`').count();
                let t = t.trim_end();
                if t.chars().all(|c| c == '`') && t.len() >= ticks {
                    open = None;
                }
            }
        }
    }
    open
}

/// One page of `text` from the cursor, strictly within `max_lines`/`max_tokens`.
///
/// Before cutting the body, one line is reserved for a closing fence (when the cut lands
/// inside a code block) and one for the `--cursor "cur_..."` hint; a page that starts inside
/// a code block reopens it with the original fence line.
fn paginate_lines(text: &str, budget: &CliBudget<'_>, query_hash: u64) -> Result<String> {
    let (start, page) = match budget.cursor {
        None => (0, 0),
        Some(c) => {
            let cur = decode_cursor(c).context("Invalid --cursor value")?;
            if cur.query_hash.is_some_and(|h| h != query_hash) {
                bail!(
                    "--cursor does not match this request (arguments or content changed); restart without --cursor"
                );
            }
            let at_line_start =
                cur.byte_offset == 0 || text.as_bytes().get(cur.byte_offset - 1) == Some(&b'\n');
            if cur.byte_offset > text.len() || !at_line_start {
                bail!("Invalid --cursor value: offset out of range");
            }
            (cur.byte_offset, cur.page)
        }
    };
    let reopen = open_fence(&text[..start]);
    let lines: Vec<&str> = text[start..].split_inclusive('\n').collect();
    let render = |n: usize, hint: bool| -> String {
        let mut out = String::new();
        if let Some(f) = reopen {
            out.push_str(f);
            out.push('\n');
        }
        let body: String = lines[..n].concat();
        out.push_str(&body);
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        if open_fence(&out).is_some() {
            out.push_str("```\n");
        }
        if hint {
            let cursor = encode_cursor(&CursorData {
                byte_offset: start + body.len(),
                page: page + 1,
                query_hash: Some(query_hash),
            });
            out.push_str(&format!(
                "[page {}: truncated, rerun with the same arguments and --cursor \"{cursor}\"]\n",
                page + 1
            ));
        }
        out
    };
    let whole = render(lines.len(), false);
    if budget.fits(&whole) {
        return Ok(whole);
    }
    // Largest body that fits together with the reserved fence and hint lines.
    let (mut lo, mut hi) = (0usize, lines.len().saturating_sub(1));
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if budget.fits(&render(mid, true)) {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    while lo > 0 && !budget.fits(&render(lo, true)) {
        lo -= 1;
    }
    if lo == 0 {
        bail!("Output budget too small for a single line: increase --max-lines/--max-tokens");
    }
    Ok(render(lo, true))
}

pub fn run(global: &GlobalArgs, args: &PackArgs) -> Result<ExitCode> {
    // `--files a.rs b.rs` turns `b.rs` into the positional PATH: say how to list files.
    if args.path.is_file() {
        bail!(
            "PATH {:?} is a file, not a project directory. To pack several files, repeat the flag \
             (`--files a.rs --files b.rs`) or separate them with commas (`--files a.rs,b.rs`).",
            args.path
        );
    }
    // `-o -` is stdout, the same as no `-o`; `./-` still names a file.
    let output = args.output.as_deref().filter(|p| p.as_os_str() != "-");
    let project = global.load_project(&args.path, None)?;
    let index = project.load_l0_index()?;
    let compress = !args.no_compress;
    let style = PackStyle::try_parse(&args.style)?;
    let mode = match &args.mode {
        Some(m) => PackMode::try_parse(m)?,
        None if args.toc || args.signatures_only => PackMode::Toc,
        None if compress => PackMode::Compressed,
        None => PackMode::Full,
    };
    let options = compress_options(style, mode, args);
    let mut req = PackRequest::new(&project.root, &args.subsystem_id);
    req.files = &args.files;
    req.symbols = &args.symbols;
    req.mode = mode;
    req.style = style;
    req.options = options;
    let packed = pack_subsystem_with(&project.root, &project.knowledge_dir, &index, &req)?;

    let tel = telemetry_scope(&project);
    if tel.is_active() {
        let cache = project.metrics_cache();
        let source_tokens: usize = packed
            .subsystems
            .iter()
            .map(|s| subsystem_tokens_cached(&cache, s))
            .sum();
        let _ = cache.save();
        tel.efficiency(
            "context_pack",
            source_tokens,
            &packed.content,
            false,
            0,
            false,
            false,
        );
    }

    let mut budget = CliBudget {
        max_lines: args.max_lines.filter(|n| *n > 0),
        max_tokens: args.max_tokens,
        cursor: args.cursor.as_deref(),
    };
    // repomix knows nothing of the output budget (G4): a budgeted run stays built-in.
    if args.repomix && budget.is_active() {
        eprintln!("--repomix ignored: --max-lines/--max-tokens/--cursor use the built-in packer");
    }
    if args.repomix && !budget.is_active() && is_binary_available("repomix") {
        let mut cmd = Command::new("repomix");
        cmd.arg("--include")
            .arg(packed.files.join(","))
            .arg("--style")
            .arg(repomix_style(style))
            .arg("--no-security-check")
            .arg("-o")
            .arg(output.unwrap_or("-".as_ref()))
            .current_dir(&project.root);
        if compress {
            cmd.arg("--compress");
        }
        if cmd.status().map(|s| s.success()).unwrap_or(false) {
            return Ok(ExitCode::SUCCESS);
        }
        eprintln!("repomix failed; falling back to the built-in packer");
    }

    // Decided after repomix, so that the built-in fallback is paged too.
    let default_pages = !args.files.is_empty()
        && output.is_none()
        && args.max_lines.is_none()
        && args.max_tokens.is_none();
    if default_pages {
        budget.max_lines = Some(DEFAULT_FILES_MAX_LINES);
    }

    let content = if budget.is_active() {
        // Default pages never lower the level of detail: the caller named the files.
        let levels = ladder(style, mode, options, args, !default_pages);
        let mode_name = format!("{mode:?}");
        let style_name = format!("{style:?}");
        let mut query: Vec<&str> = vec![&args.subsystem_id, &style_name, &mode_name];
        query.extend(args.files.iter().map(String::as_str));
        query.push("--symbols");
        query.extend(args.symbols.iter().map(String::as_str));
        let mut first = Some(packed.content.clone());
        apply_cli_budget(&levels, &budget, &query, &mut |level| {
            if let Some(text) = first.take() {
                return Ok(text);
            }
            render_budget_level(
                &project.root,
                &project.knowledge_dir,
                &index,
                &req,
                &packed,
                level,
            )
        })?
    } else {
        packed.content.clone()
    };

    match output {
        Some(path) => {
            std::fs::write(path, &content)
                .with_context(|| format!("Failed to write {:?}", path))?;
            eprintln!(
                "{}",
                format!(
                    "Packed {} file(s), ~{} tokens into {}",
                    packed.files.len(),
                    count_tokens(&content),
                    path.display()
                )
                .green()
                .bold()
            );
        }
        None => std::io::stdout().write_all(content.as_bytes())?,
    }
    Ok(ExitCode::SUCCESS)
}

/// Renders a degraded budget level reusing `packed.files` and `packed.subsystems`,
/// falling back to `pack_subsystem_with` only when an L1 card without file lists was used.
fn render_budget_level(
    root: &Path,
    knowledge_dir: &Path,
    index: &L0Index,
    req: &PackRequest<'_>,
    packed: &PackedSubsystems,
    level: &BudgetLevel,
) -> Result<String> {
    let mut r = *req;
    r.style = level.style;
    r.mode = level.mode;
    r.options = level.options;
    let uses_l1_fallback = packed
        .subsystems
        .iter()
        .any(|s| s.files.is_empty() && s.key_files.is_empty());
    if uses_l1_fallback || packed.files.is_empty() || packed.subsystems.is_empty() {
        return Ok(pack_subsystem_with(root, knowledge_dir, index, &r)?.content);
    }
    let sub_refs: Vec<&SubsystemInfo> = packed.subsystems.iter().collect();
    Ok(pack_files_with(root, &sub_refs, &packed.files, &r))
}

/// Ladder rungs for the requested style/mode.
///
/// An explicit full mode (`--no-compress` / `--mode full`) asks for bodies, so it is never
/// degraded and goes straight to pagination, as does any run with `degrade` off; `toc` is the
/// last rung.
fn ladder(
    style: PackStyle,
    mode: PackMode,
    options: CompressOptions,
    args: &PackArgs,
    degrade: bool,
) -> Vec<BudgetLevel> {
    let mut levels = vec![BudgetLevel {
        style,
        mode,
        options,
        prefix: None,
    }];
    if !degrade || mode != PackMode::Compressed {
        return levels;
    }
    if style != PackStyle::Compact {
        levels.push(BudgetLevel {
            style: PackStyle::Compact,
            mode: PackMode::Compressed,
            options: compress_options(PackStyle::Compact, PackMode::Compressed, args),
            prefix: Some(AUTO_COMPACT_PREFIX),
        });
    }
    levels.push(BudgetLevel {
        style: PackStyle::Compact,
        mode: PackMode::Toc,
        options: compress_options(PackStyle::Compact, PackMode::Toc, args),
        prefix: Some(AUTO_TOC_PREFIX),
    });
    levels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repomix_style_maps_all_styles() {
        assert_eq!(repomix_style(PackStyle::Compact), "plain");
        assert_eq!(repomix_style(PackStyle::Markdown), "markdown");
        assert_eq!(repomix_style(PackStyle::Xml), "xml");
    }

    fn level(prefix: Option<&'static str>) -> BudgetLevel {
        BudgetLevel {
            style: PackStyle::Markdown,
            mode: PackMode::Full,
            options: CompressOptions::legacy(),
            prefix,
        }
    }

    fn fenced_doc() -> String {
        let mut s = String::from("## File: `a.rs`\n```rust\n");
        for i in 0..40 {
            s.push_str(&format!("let x{i} = {i};\n"));
        }
        s.push_str("```\n");
        s
    }

    #[test]
    fn open_fence_tracks_nested_markers() {
        assert_eq!(open_fence("a\n```rust\nb\n"), Some("```rust"));
        assert_eq!(open_fence("```rust\nb\n```\n"), None);
        assert_eq!(open_fence("````md\n```\n"), Some("````md"));
    }

    #[test]
    fn apply_cli_budget_paginates_with_balanced_fences() {
        let doc = fenced_doc();
        let budget = CliBudget {
            max_lines: Some(10),
            ..Default::default()
        };
        let levels = [level(None)];
        let mut cursor: Option<String> = None;
        let mut seen = String::new();
        for _ in 0..20 {
            let b = CliBudget {
                cursor: cursor.as_deref(),
                ..budget
            };
            let page = apply_cli_budget(&levels, &b, &["q"], &mut |_| Ok(doc.clone())).unwrap();
            assert!(page.lines().count() <= 10, "{page}");
            assert_eq!(
                page.lines().filter(|l| l.starts_with("```")).count() % 2,
                0,
                "{page}"
            );
            seen.push_str(&page);
            cursor = page
                .split("--cursor \"")
                .nth(1)
                .map(|r| r.split('"').next().unwrap().to_string());
            if cursor.is_none() {
                break;
            }
        }
        assert!(cursor.is_none(), "pagination did not finish");
        for i in 0..40 {
            assert!(seen.contains(&format!("let x{i} = {i};")), "lost line {i}");
        }
    }

    #[test]
    fn apply_cli_budget_stops_at_first_fitting_level() {
        let levels = [level(None), level(Some("[auto-toc]"))];
        let budget = CliBudget {
            max_lines: Some(5),
            ..Default::default()
        };
        let mut calls = 0;
        let out = apply_cli_budget(&levels, &budget, &[], &mut |l| {
            calls += 1;
            Ok(if l.prefix.is_some() {
                "toc\n".into()
            } else {
                fenced_doc()
            })
        })
        .unwrap();
        assert_eq!(out, "[auto-toc]\ntoc\n");
        assert_eq!(calls, 2);
    }

    #[test]
    fn apply_cli_budget_respects_token_budget_and_rejects_foreign_cursor() {
        let doc = fenced_doc();
        let budget = CliBudget {
            max_tokens: Some(60),
            ..Default::default()
        };
        let page =
            apply_cli_budget(&[level(None)], &budget, &["a"], &mut |_| Ok(doc.clone())).unwrap();
        assert!(count_tokens(&page) <= 60, "{page}");
        let cur = page
            .split("--cursor \"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap();
        let foreign = CliBudget {
            cursor: Some(cur),
            ..budget
        };
        let err = apply_cli_budget(&[level(None)], &foreign, &["b"], &mut |_| Ok(doc.clone()))
            .unwrap_err();
        assert!(err.to_string().contains("cursor"), "{err}");
    }

    #[test]
    fn render_budget_level_matches_pack_subsystem_with() {
        use ci_core::storage::{SubsystemFile, SummarySource};

        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp =
            std::env::temp_dir().join(format!("ci_cli_pack_test_{}_{nanos}", std::process::id()));
        let root = tmp.join("repo");
        let central_kb = tmp.join("central_kb");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(central_kb.join("subsystems")).unwrap();
        std::fs::write(
            root.join("src/a.rs"),
            "pub fn alpha() -> usize {\n    1\n}\n\npub fn beta() -> usize {\n    2\n}\n",
        )
        .unwrap();
        std::fs::write(
            root.join("src/b.rs"),
            "pub fn gamma() -> usize {\n    3\n}\n",
        )
        .unwrap();
        std::fs::write(
            central_kb.join("subsystems/legacy.md"),
            "# Legacy card\n\n## Overview\nDetails.\n",
        )
        .unwrap();

        let index = L0Index {
            subsystems: vec![
                SubsystemInfo {
                    id: "core".to_string(),
                    name: "Core".to_string(),
                    summary: "s".to_string(),
                    l1_path: "subsystems/core.md".to_string(),
                    tags: vec![],
                    entrypoints: vec![],
                    key_files: vec![],
                    files: vec![
                        SubsystemFile {
                            path: "src/a.rs".to_string(),
                            is_entrypoint: true,
                            lines: 7,
                        },
                        SubsystemFile {
                            path: "src/b.rs".to_string(),
                            is_entrypoint: false,
                            lines: 3,
                        },
                    ],
                    key_symbols: vec![],
                    symbols_digest: None,
                    test_command: None,
                    tokens: 0,
                    parent: None,
                    summary_source: SummarySource::Heuristic,
                    summary_model: None,
                    needs_review: false,
                },
                SubsystemInfo {
                    id: "legacy".to_string(),
                    name: "Legacy".to_string(),
                    summary: "l".to_string(),
                    l1_path: "subsystems/legacy.md".to_string(),
                    tags: vec![],
                    entrypoints: vec![],
                    key_files: vec![],
                    files: vec![],
                    key_symbols: vec![],
                    symbols_digest: None,
                    test_command: None,
                    tokens: 0,
                    parent: None,
                    summary_source: SummarySource::Heuristic,
                    summary_model: None,
                    needs_review: false,
                },
            ],
            ..L0Index::default()
        };

        let files_filter = ["a.rs".to_string()];
        let symbols_filter = ["alpha".to_string()];
        for (sub_id, files, symbols) in [
            ("core", &[][..], &[][..]),
            ("core", &files_filter[..], &symbols_filter[..]),
            ("legacy", &[][..], &[][..]),
        ] {
            let mut req = PackRequest::new(&root, sub_id);
            req.files = files;
            req.symbols = symbols;
            req.style = PackStyle::Markdown;
            req.mode = PackMode::Compressed;
            req.options = CompressOptions::for_style_and_mode(req.style, req.mode);
            let packed = pack_subsystem_with(&root, &central_kb, &index, &req).unwrap();

            for (style, mode) in [
                (PackStyle::Compact, PackMode::Compressed),
                (PackStyle::Compact, PackMode::Toc),
            ] {
                let lvl = BudgetLevel {
                    style,
                    mode,
                    options: CompressOptions::for_style_and_mode(style, mode),
                    prefix: None,
                };
                let got =
                    render_budget_level(&root, &central_kb, &index, &req, &packed, &lvl).unwrap();
                let mut ref_req = req;
                ref_req.style = lvl.style;
                ref_req.mode = lvl.mode;
                ref_req.options = lvl.options;
                let expected = pack_subsystem_with(&root, &central_kb, &index, &ref_req)
                    .unwrap()
                    .content;
                assert_eq!(got, expected, "sub={sub_id} style={style:?} mode={mode:?}");
            }
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
