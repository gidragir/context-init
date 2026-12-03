//! `hook <event>`: low-latency lifecycle hooks for Claude Code and Antigravity.

use anyhow::Result;
use clap::{Args, Subcommand, ValueEnum};
use serde_json::{Map, Value};
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use ci_core::analysis::REPO_KNOWLEDGE_DIR;
use ci_core::config::{CliOverrides, Config, StorageMode, StoragePaths};
use ci_core::storage::{normalize_path_str, validate_subsystem_id, L0Index};
use ci_mcp::ResolvedProject;

const KNOWLEDGE_DENY_REASON: &str = "Direct read of .context-init/knowledge/ is forbidden. Use MCP tools (context_get_subsystems, context_get_subsystem, context_pack, context_search) or CLI 'rtk context-init search/pack' instead.";

#[derive(Args, Debug, Clone)]
pub struct HookArgs {
    #[command(subcommand)]
    pub event: HookEvent,
}

#[derive(Subcommand, Debug, Clone)]
pub enum HookEvent {
    /// Evaluate a PreToolUse hook event from stdin JSON (Claude Code or Antigravity)
    PreToolUse(PreToolUseArgs),
    /// Alias for `pre-tool-use --harness claude`
    #[command(hide = true)]
    ClaudePreRead(PreToolUseArgs),
    /// Alias for `pre-tool-use --harness agy`
    #[command(hide = true)]
    AgyPreRead(PreToolUseArgs),
}

#[derive(Args, Debug, Clone, Default)]
pub struct PreToolUseArgs {
    /// Output format: auto-detect from stdin payload, claude, or agy
    #[arg(long, value_enum, default_value_t = HookHarness::Auto)]
    pub harness: HookHarness,
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HookHarness {
    #[default]
    Auto,
    Claude,
    Agy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutputFormat {
    Claude,
    Agy,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct HookDecision {
    allow: bool,
    subsystem_id: Option<String>,
    reason: Option<String>,
}

impl HookDecision {
    fn allow(subsystem_id: Option<String>) -> Self {
        let reason = subsystem_id.as_ref().map(|id| {
            format!(
                "File belongs to subsystem `{id}`. Prefer `rtk context-init pack {id} --compress` or MCP `context_pack` for surrounding context."
            )
        });
        Self {
            allow: true,
            subsystem_id,
            reason,
        }
    }

    fn deny_knowledge(subsystem_id: Option<String>) -> Self {
        let reason = match &subsystem_id {
            Some(id) => format!(
                "{KNOWLEDGE_DENY_REASON} Target card belongs to subsystem `{id}` (`rtk context-init pack {id} --compress`)."
            ),
            None => KNOWLEDGE_DENY_REASON.to_string(),
        };
        Self {
            allow: false,
            subsystem_id,
            reason: Some(reason),
        }
    }
}

/// Runs the selected lifecycle hook handler, reading stdin JSON and writing the JSON decision.
pub fn run(args: &HookArgs) -> Result<ExitCode> {
    let (pre_args, default_harness) = match &args.event {
        HookEvent::PreToolUse(a) => (a, HookHarness::Auto),
        HookEvent::ClaudePreRead(a) => (a, HookHarness::Claude),
        HookEvent::AgyPreRead(a) => (a, HookHarness::Agy),
    };
    let effective_harness = match pre_args.harness {
        HookHarness::Auto => default_harness,
        explicit => explicit,
    };

    let raw = read_stdin_if_piped();
    let cwd = std::env::current_dir().ok();
    let (format, decision) = evaluate_pre_tool_use(&raw, effective_harness, cwd.as_deref());
    let json = serialize_decision(format, &decision)?;
    let mut stdout = std::io::stdout().lock();
    stdout.write_all(json.as_bytes())?;
    stdout.write_all(b"\n")?;
    Ok(ExitCode::SUCCESS)
}

fn read_stdin_if_piped() -> String {
    let mut stdin = std::io::stdin();
    if stdin.is_terminal() {
        return String::new();
    }
    let mut buf = String::new();
    let _ = stdin.read_to_string(&mut buf);
    buf
}

fn serialize_decision(format: OutputFormat, decision: &HookDecision) -> Result<String> {
    let mut root = Map::new();
    match format {
        OutputFormat::Agy => {
            root.insert(
                "decision".to_string(),
                Value::String(if decision.allow { "allow" } else { "deny" }.to_string()),
            );
            if let Some(id) = &decision.subsystem_id {
                root.insert("subsystem_id".to_string(), Value::String(id.clone()));
            }
            if let Some(reason) = &decision.reason {
                root.insert("reason".to_string(), Value::String(reason.clone()));
            }
        }
        OutputFormat::Claude => {
            if let Some(id) = &decision.subsystem_id {
                root.insert("subsystem_id".to_string(), Value::String(id.clone()));
            }
            let mut hook_out = Map::new();
            hook_out.insert(
                "hookEventName".to_string(),
                Value::String("PreToolUse".to_string()),
            );
            hook_out.insert(
                "permissionDecision".to_string(),
                Value::String(if decision.allow { "allow" } else { "deny" }.to_string()),
            );
            if let Some(reason) = &decision.reason {
                let key = if decision.allow {
                    "additionalContext"
                } else {
                    "permissionDecisionReason"
                };
                hook_out.insert(key.to_string(), Value::String(reason.clone()));
            }
            root.insert("hookSpecificOutput".to_string(), Value::Object(hook_out));
        }
    }
    Ok(serde_json::to_string(&Value::Object(root))?)
}

fn detect_output_format(value: Option<&Value>, harness: HookHarness) -> OutputFormat {
    match harness {
        HookHarness::Claude => return OutputFormat::Claude,
        HookHarness::Agy => return OutputFormat::Agy,
        HookHarness::Auto => {}
    }
    let Some(obj) = value.and_then(Value::as_object) else {
        return OutputFormat::Agy;
    };
    if obj.contains_key("tool_input")
        || obj.contains_key("hook_event_name")
        || obj.contains_key("session_id")
        || obj.contains_key("tool_name")
    {
        OutputFormat::Claude
    } else {
        OutputFormat::Agy
    }
}

fn evaluate_pre_tool_use(
    raw_stdin: &str,
    harness: HookHarness,
    process_cwd: Option<&Path>,
) -> (OutputFormat, HookDecision) {
    let trimmed = raw_stdin.trim();
    let value = (!trimmed.is_empty())
        .then(|| serde_json::from_str::<Value>(trimmed).ok())
        .flatten();
    let format = detect_output_format(value.as_ref(), harness);
    let Some(raw_target) = value.as_ref().and_then(extract_target_path) else {
        return (format, HookDecision::allow(None));
    };

    let cwd_hint = value
        .as_ref()
        .and_then(extract_cwd_hint)
        .or_else(|| process_cwd.map(Path::to_path_buf));
    let resolved_target = resolve_target_path(&raw_target, cwd_hint.as_deref());
    let target_norm = clean_path(&resolved_target);
    let raw_norm = clean_lexical_path(&raw_target);
    let target_canon = canonicalize_best_effort(&resolved_target);
    let target_canon_norm = target_canon.as_deref().map(clean_path);

    // Fast knowledge-path check (in-repo `.context-init/knowledge/**` or central store).
    if let Some(card_sub) =
        check_known_knowledge_path(&raw_norm, &target_norm, target_canon_norm.as_deref(), None)
    {
        return (format, HookDecision::deny_knowledge(card_sub));
    }

    let Some(kb) = find_knowledge_base(
        &resolved_target,
        target_canon.as_deref(),
        cwd_hint.as_deref(),
    ) else {
        return (format, HookDecision::allow(None));
    };

    if let Some(card_sub) = check_known_knowledge_path(
        &raw_norm,
        &target_norm,
        target_canon_norm.as_deref(),
        Some(&kb.knowledge_dir),
    ) {
        return (format, HookDecision::deny_knowledge(card_sub));
    }

    let Some(index) = kb.index else {
        return (format, HookDecision::allow(None));
    };

    let subsystem_id =
        resolve_subsystem_for_target(&kb.root, &resolved_target, target_canon.as_deref(), &index);
    (format, HookDecision::allow(subsystem_id))
}

fn extract_target_path(v: &Value) -> Option<String> {
    let candidates = [
        v.pointer("/tool_input/file_path"),
        v.pointer("/tool_input/path"),
        v.pointer("/toolCall/args/Path"),
        v.pointer("/toolCall/args/AbsolutePath"),
        v.pointer("/toolCall/args/file_path"),
        v.pointer("/toolCall/args/path"),
        v.get("file_path"),
        v.get("path"),
    ];
    candidates
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::trim)
        .find(|s| !s.is_empty())
        .map(str::to_string)
}

fn extract_cwd_hint(v: &Value) -> Option<PathBuf> {
    let candidates = [v.get("cwd"), v.pointer("/workspacePaths/0")];
    candidates
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::trim)
        .find(|s| !s.is_empty())
        .map(PathBuf::from)
}

fn resolve_target_path(raw_target: &str, cwd_hint: Option<&Path>) -> PathBuf {
    let normalized = raw_target.replace('\\', "/");
    let p = Path::new(&normalized);
    if p.is_absolute() {
        p.to_path_buf()
    } else if let Some(cwd) = cwd_hint {
        cwd.join(p)
    } else {
        p.to_path_buf()
    }
}

/// Normalizes path separators and collapses `.` / `..` segments lexically without requiring
/// the path to exist on disk.
fn clean_lexical_path(raw: &str) -> String {
    let norm = normalize_path_str(raw);
    if norm.is_empty() {
        return String::new();
    }

    let (prefix, rest) = if let Some(r) = norm.strip_prefix('/') {
        ("/", r)
    } else {
        let bytes = norm.as_bytes();
        if bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && bytes[2] == b'/'
        {
            (&norm[..3], &norm[3..])
        } else {
            ("", norm.as_str())
        }
    };

    let mut stack: Vec<&str> = Vec::new();
    for seg in rest.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if let Some(last) = stack.last() {
                    if *last != ".." {
                        stack.pop();
                        continue;
                    }
                }
                if prefix.is_empty() {
                    stack.push("..");
                }
            }
            s => stack.push(s),
        }
    }

    if prefix.is_empty() {
        if stack.is_empty() {
            ".".to_string()
        } else {
            stack.join("/")
        }
    } else {
        format!("{prefix}{}", stack.join("/"))
    }
}

/// Canonicalizes `path` when possible, or canonicalizes its deepest existing ancestor and
/// re-attaches the non-existent suffix.
fn canonicalize_best_effort(path: &Path) -> Option<PathBuf> {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return Some(canon);
    }
    let mut suffix: Vec<std::ffi::OsString> = Vec::new();
    let mut cur = path;
    loop {
        if cur.exists() {
            let mut base = std::fs::canonicalize(cur).ok()?;
            for part in suffix.into_iter().rev() {
                base.push(part);
            }
            return Some(base);
        }
        let name = cur.file_name()?.to_os_string();
        suffix.push(name);
        cur = cur.parent()?;
    }
}

fn clean_path(path: &Path) -> String {
    clean_lexical_path(&path.to_string_lossy())
}

fn strip_any_dir_prefix<'a>(paths: &[&'a str], dir: &Path) -> Option<&'a str> {
    let dir_norm = clean_path(dir);
    let dir_canon_norm = canonicalize_best_effort(dir).map(|c| clean_path(&c));
    for base in [Some(dir_norm.as_str()), dir_canon_norm.as_deref()]
        .into_iter()
        .flatten()
    {
        for p in paths {
            if let Some(rest) = strip_dir_prefix(p, base) {
                return Some(rest);
            }
        }
    }
    None
}

fn check_known_knowledge_path(
    raw_norm: &str,
    target_norm: &str,
    target_canon_norm: Option<&str>,
    knowledge_dir: Option<&Path>,
) -> Option<Option<String>> {
    let mut paths = vec![raw_norm, target_norm];
    if let Some(c) = target_canon_norm {
        paths.push(c);
    }

    for p in &paths {
        if let Some(rel) = extract_repo_knowledge_subpath(p) {
            return Some(extract_card_subsystem(rel));
        }
    }

    if let Some(kd) = knowledge_dir {
        if let Some(rel) = strip_any_dir_prefix(&paths, kd) {
            return Some(extract_card_subsystem(rel));
        }
    }

    // Also guard central storage directory even when called without a matching project cwd.
    let central_root = StoragePaths::resolve(None)
        .data_dir
        .join("context-init/projects");
    if let Some(rest) = strip_any_dir_prefix(&paths, &central_root) {
        if let Some((_, after_id)) = rest.split_once('/') {
            if after_id == "knowledge" {
                return Some(None);
            }
            if let Some(rel) = after_id.strip_prefix("knowledge/") {
                return Some(extract_card_subsystem(rel));
            }
        }
    }

    None
}

fn extract_repo_knowledge_subpath(norm: &str) -> Option<&str> {
    if norm == REPO_KNOWLEDGE_DIR {
        return Some("");
    }
    if let Some(rest) = norm.strip_prefix(".context-init/knowledge/") {
        return Some(rest);
    }
    if norm.ends_with("/.context-init/knowledge") {
        return Some("");
    }
    norm.split_once("/.context-init/knowledge/")
        .map(|(_, rest)| rest)
}

fn strip_dir_prefix<'a>(path: &'a str, dir: &str) -> Option<&'a str> {
    if path == dir {
        return Some("");
    }
    let with_slash = path.strip_prefix(dir)?;
    with_slash.strip_prefix('/')
}

fn extract_card_subsystem(rel_inside_kb: &str) -> Option<String> {
    let file = rel_inside_kb.strip_prefix("subsystems/")?;
    let id = file.strip_suffix(".md")?;
    validate_subsystem_id(id).ok().map(|()| id.to_string())
}

struct ProjectKnowledgeBase {
    root: PathBuf,
    knowledge_dir: PathBuf,
    index: Option<L0Index>,
}

fn find_knowledge_base(
    resolved_target: &Path,
    target_canon: Option<&Path>,
    cwd_hint: Option<&Path>,
) -> Option<ProjectKnowledgeBase> {
    let mut start_dirs: Vec<PathBuf> = Vec::new();
    push_start_dir(&mut start_dirs, resolved_target);
    if let Some(c) = target_canon {
        push_start_dir(&mut start_dirs, c);
    }
    if let Some(cwd) = cwd_hint {
        push_unique_dir(&mut start_dirs, cwd);
        if let Ok(canon_cwd) = std::fs::canonicalize(cwd) {
            push_unique_dir(&mut start_dirs, &canon_cwd);
        }
    }

    let mut marker_root: Option<PathBuf> = None;

    for start in &start_dirs {
        for ancestor in start.ancestors() {
            let kb_dir = ancestor.join(REPO_KNOWLEDGE_DIR);
            let idx_path = kb_dir.join("L0_index.json");
            if idx_path.is_file() {
                let index = L0Index::load_from_file(&idx_path).ok();
                return Some(ProjectKnowledgeBase {
                    root: ancestor.to_path_buf(),
                    knowledge_dir: kb_dir,
                    index,
                });
            }
            if marker_root.is_none()
                && (ancestor.join(".context-init.toml").is_file() || ancestor.join(".git").exists())
            {
                marker_root = Some(ancestor.to_path_buf());
            }
        }
    }

    // Fallback for `storage = "central"` without spawning `git` when repo mode is configured.
    let hint_root = marker_root.or_else(|| cwd_hint.map(Path::to_path_buf))?;
    let cfg = Config::load(Some(&hint_root), &CliOverrides::default()).ok()?;
    if cfg.storage != StorageMode::Central {
        return None;
    }
    let project = ResolvedProject::load(hint_root).ok()?;
    let idx_path = project.knowledge_dir.join("L0_index.json");
    let index = if idx_path.is_file() {
        L0Index::load_from_file(&idx_path).ok()
    } else {
        None
    };
    Some(ProjectKnowledgeBase {
        root: project.root,
        knowledge_dir: project.knowledge_dir,
        index,
    })
}

fn push_start_dir(dirs: &mut Vec<PathBuf>, target: &Path) {
    let start = if target.is_dir() {
        Some(target)
    } else {
        target.parent()
    };
    if let Some(dir) = start {
        push_unique_dir(dirs, dir);
    }
}

fn push_unique_dir(dirs: &mut Vec<PathBuf>, dir: &Path) {
    if !dir.as_os_str().is_empty() && !dirs.iter().any(|d| d == dir) {
        dirs.push(dir.to_path_buf());
    }
}

fn resolve_subsystem_for_target(
    project_root: &Path,
    resolved_target: &Path,
    target_canon: Option<&Path>,
    index: &L0Index,
) -> Option<String> {
    let rel = relative_to_project(project_root, resolved_target, target_canon)?;
    resolve_subsystem_for_rel_path(index, &rel)
}

fn relative_to_project(
    project_root: &Path,
    resolved_target: &Path,
    target_canon: Option<&Path>,
) -> Option<String> {
    let root_norm = clean_path(project_root);
    let target_norm = clean_path(resolved_target);
    if let Some(rel) = strip_dir_prefix(&target_norm, &root_norm).filter(|r| !r.is_empty()) {
        return Some(rel.to_string());
    }

    let root_canon = std::fs::canonicalize(project_root)
        .ok()
        .map(|p| clean_path(&p));
    if let (Some(rc), Some(tc)) = (root_canon, target_canon) {
        let tc_norm = clean_path(tc);
        if let Some(rel) = strip_dir_prefix(&tc_norm, &rc).filter(|r| !r.is_empty()) {
            return Some(rel.to_string());
        }
    }
    None
}

fn resolve_subsystem_for_rel_path(index: &L0Index, rel_path: &str) -> Option<String> {
    let target = normalize_path_str(rel_path);
    if target.is_empty() {
        return None;
    }

    // 1. Exact file match in `files`, `entrypoints`, or `key_files`.
    for sub in &index.subsystems {
        if sub
            .files
            .iter()
            .any(|f| normalize_path_str(&f.path) == target)
            || sub
                .entrypoints
                .iter()
                .any(|p| normalize_path_str(p) == target)
            || sub
                .key_files
                .iter()
                .any(|p| normalize_path_str(p) == target)
        {
            return Some(sub.id.clone());
        }
    }

    // 2. Fallback for newly created / unlisted files: deepest matching directory prefix.
    let mut dir = target.as_str();
    while let Some((parent, _)) = dir.rsplit_once('/') {
        if parent.is_empty() {
            break;
        }
        let prefix = format!("{parent}/");
        let mut best: Option<(&str, usize, usize)> = None;
        for sub in &index.subsystems {
            let mut direct_hits = 0usize;
            let mut total_hits = 0usize;
            for f in &sub.files {
                let fp = normalize_path_str(&f.path);
                if let Some(rest) = fp.strip_prefix(&prefix) {
                    total_hits += 1;
                    if !rest.contains('/') {
                        direct_hits += 1;
                    }
                }
            }
            if total_hits > 0 {
                let replace = match best {
                    None => true,
                    Some((_, best_direct, best_total)) => {
                        (direct_hits, total_hits) > (best_direct, best_total)
                    }
                };
                if replace {
                    best = Some((&sub.id, direct_hits, total_hits));
                }
            }
        }
        if let Some((id, _, _)) = best {
            return Some(id.to_string());
        }
        dir = parent;
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use ci_core::storage::{SubsystemFile, SubsystemInfo};

    fn sample_index() -> L0Index {
        L0Index {
            subsystems: vec![
                SubsystemInfo {
                    id: "crates_ci-core".to_string(),
                    files: vec![SubsystemFile {
                        path: "crates/ci-core/src/lib.rs".to_string(),
                        is_entrypoint: true,
                        lines: 0,
                    }],
                    ..Default::default()
                },
                SubsystemInfo {
                    id: "crates_ci-core_analysis".to_string(),
                    files: vec![SubsystemFile {
                        path: "crates/ci-core/src/analysis/mod.rs".to_string(),
                        is_entrypoint: true,
                        lines: 0,
                    }],
                    ..Default::default()
                },
                SubsystemInfo {
                    id: "src_cli".to_string(),
                    files: vec![
                        SubsystemFile {
                            path: "src/cli/mod.rs".to_string(),
                            is_entrypoint: true,
                            lines: 0,
                        },
                        SubsystemFile {
                            path: "src/cli/check.rs".to_string(),
                            is_entrypoint: false,
                            lines: 0,
                        },
                    ],
                    ..Default::default()
                },
            ],
            ..Default::default()
        }
    }

    #[test]
    fn clean_lexical_path_collapses_dot_segments_and_slashes() {
        assert_eq!(
            clean_lexical_path(r"C:\repo\src\..\.context-init\knowledge\L0_index.json"),
            "C:/repo/.context-init/knowledge/L0_index.json"
        );
        assert_eq!(
            clean_lexical_path("src/../.context-init/knowledge"),
            ".context-init/knowledge"
        );
        assert_eq!(clean_lexical_path("/a/b/../c/./d.rs"), "/a/c/d.rs");
    }

    #[test]
    fn knowledge_path_blocking_matches_boundaries_only() {
        assert_eq!(
            check_known_knowledge_path(
                ".context-init/knowledge/L0_index.json",
                "/repo/.context-init/knowledge/L0_index.json",
                None,
                None
            ),
            Some(None)
        );
        assert_eq!(
            check_known_knowledge_path(
                "/repo/.context-init/knowledge/subsystems/src_cli.md",
                "/repo/.context-init/knowledge/subsystems/src_cli.md",
                None,
                None
            ),
            Some(Some("src_cli".to_string()))
        );
        assert_eq!(
            check_known_knowledge_path(
                "/repo/.context-init.toml",
                "/repo/.context-init.toml",
                None,
                None
            ),
            None
        );
    }

    #[test]
    fn subsystem_resolution_exact_and_deepest_dir_fallback() {
        let index = sample_index();
        assert_eq!(
            resolve_subsystem_for_rel_path(&index, "src/cli/mod.rs").as_deref(),
            Some("src_cli")
        );
        // Unlisted new file in `src/cli` resolves to `src_cli`.
        assert_eq!(
            resolve_subsystem_for_rel_path(&index, "src/cli/hook.rs").as_deref(),
            Some("src_cli")
        );
        // Deepest parent directory wins over outer crate subsystem.
        assert_eq!(
            resolve_subsystem_for_rel_path(&index, "crates/ci-core/src/analysis/new_mod.rs")
                .as_deref(),
            Some("crates_ci-core_analysis")
        );
        // Unrelated root file does not falsely match.
        assert_eq!(resolve_subsystem_for_rel_path(&index, "README.md"), None);
    }

    #[test]
    fn harness_auto_detection_distinguishes_claude_and_agy() {
        let claude: Value = serde_json::json!({
            "tool_name": "Read",
            "tool_input": {"file_path": "src/main.rs"}
        });
        assert_eq!(
            detect_output_format(Some(&claude), HookHarness::Auto),
            OutputFormat::Claude
        );

        let agy: Value = serde_json::json!({
            "toolCall": {"name": "read_file", "args": {"Path": "src/main.rs"}}
        });
        assert_eq!(
            detect_output_format(Some(&agy), HookHarness::Auto),
            OutputFormat::Agy
        );

        let generic: Value = serde_json::json!({"file_path": "src/main.rs"});
        assert_eq!(
            detect_output_format(Some(&generic), HookHarness::Auto),
            OutputFormat::Agy
        );
    }
}
