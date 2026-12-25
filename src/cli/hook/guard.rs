//! `hook guard`: what to tell an agent about the files a tool call is about to read.
//! It never grants permission, and whatever it cannot work out ends in silence.

use ci_core::analysis::file_kind::lang_ext_of_content;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use ci_core::analysis::pack::has_code_outline;
use ci_core::config::{is_rtk_available, CliOverrides, Config, GuardMode};
use ci_core::guidance::{knowledge_deny_text, large_file_text, outline_command};
use ci_core::storage::validate_subsystem_id;
use ci_core::telemetry::navigation::{NavAction, NavDecision};

use super::event::{parse_event, Agent, ToolAction, ToolEvent};
use super::record;
use super::shell::{parse_shell, ShellOp};
use super::target::{
    canonicalize_best_effort, check_known_knowledge_path, clean_lexical_path, clean_path,
    exact_subsystem, find_knowledge_base, relative_to_project, resolve_target_path,
    ProjectKnowledgeBase,
};
use super::HookHarness;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Verdict {
    Silent,
    Hint(String),
    Deny(String),
}

/// One thing the call does, as the navigation log records it.
pub(super) struct Access {
    pub action: NavAction,
    pub rel_path: Option<String>,
    pub lines: Option<usize>,
    pub covered: bool,
    pub decision: NavDecision,
}

struct Outcome {
    verdict: Verdict,
    accesses: Vec<Access>,
    /// The project the call belongs to; nothing is recorded without one.
    root: Option<PathBuf>,
}

pub(super) fn run(harness: HookHarness, raw: &str) -> ExitCode {
    let agent = match harness {
        HookHarness::Agy => Agent::Antigravity,
        HookHarness::Claude => Agent::Claude,
        HookHarness::Auto if raw.contains("\"toolCall\"") => Agent::Antigravity,
        HookHarness::Auto => Agent::Claude,
    };
    let Some(event) = parse_event(raw, agent) else {
        return ExitCode::SUCCESS;
    };
    let outcome = decide(&event);
    if let Some(out) = render(agent, &outcome.verdict) {
        let _ = writeln!(std::io::stdout().lock(), "{out}");
    }
    if let Some(root) = &outcome.root {
        record::record(&event, root, &outcome.accesses);
    }
    ExitCode::SUCCESS
}

fn render(agent: Agent, verdict: &Verdict) -> Option<serde_json::Value> {
    use serde_json::json;
    Some(match (agent, verdict) {
        (_, Verdict::Silent) | (Agent::Antigravity, Verdict::Hint(_)) => return None,
        (Agent::Antigravity, Verdict::Deny(reason)) => {
            json!({"decision": "deny", "reason": reason})
        }
        (Agent::Claude, Verdict::Deny(reason)) => json!({"hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": reason,
        }}),
        (Agent::Claude, Verdict::Hint(text)) => json!({"hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "additionalContext": text,
        }}),
    })
}

fn decide(event: &ToolEvent) -> Outcome {
    let mut outcome = Outcome {
        verdict: Verdict::Silent,
        accesses: Vec::new(),
        root: None,
    };
    let cwd = event.cwd.clone();
    match &event.action {
        ToolAction::Read { path, whole } => {
            read(event, &mut outcome, path, cwd.as_deref(), *whole, true)
        }
        ToolAction::Shell {
            command,
            cwd: shell_cwd,
        } => {
            let base = shell_cwd.clone().or(cwd);
            for op in parse_shell(command).unwrap_or_default() {
                match op {
                    ShellOp::Read {
                        path,
                        cwd: moved,
                        whole,
                    } => {
                        let dir = match moved {
                            Some(m) => base.as_deref().map(|b| b.join(m)),
                            None => base.clone(),
                        };
                        read(event, &mut outcome, &path, dir.as_deref(), whole, false);
                    }
                    ShellOp::Search => other(&mut outcome, base.as_deref(), NavAction::CodeSearch),
                    ShellOp::Navigation => {
                        other(&mut outcome, base.as_deref(), NavAction::Navigation)
                    }
                }
            }
        }
        ToolAction::Search => other(&mut outcome, cwd.as_deref(), NavAction::CodeSearch),
        ToolAction::Navigation => other(&mut outcome, cwd.as_deref(), NavAction::Navigation),
        ToolAction::Edit { path } => edit(&mut outcome, path, cwd.as_deref()),
        ToolAction::Other => {}
    }
    // A refused call runs none of its reads.
    if matches!(outcome.verdict, Verdict::Deny(_)) {
        for access in &mut outcome.accesses {
            access.decision = NavDecision::Deny;
        }
    }
    outcome
}

/// Where a named file is: its project, its path inside it and whether it is
/// part of the knowledge base.
struct Target {
    path: PathBuf,
    kb: Option<ProjectKnowledgeBase>,
    rel: Option<String>,
    knowledge: bool,
}

fn locate(raw: &str, cwd: Option<&Path>) -> Target {
    let path = resolve_target_path(raw, cwd);
    let canon = canonicalize_best_effort(&path);
    let canon_norm = canon.as_deref().map(clean_path);
    let raw_norm = clean_lexical_path(raw);
    let norm = clean_path(&path);
    let kb = find_knowledge_base(&path, canon.as_deref(), cwd);
    let knowledge = check_known_knowledge_path(
        &raw_norm,
        &norm,
        canon_norm.as_deref(),
        kb.as_ref().map(|kb| kb.knowledge_dir.as_path()),
    )
    .is_some();
    let rel = kb
        .as_ref()
        .and_then(|kb| relative_to_project(&kb.root, &path, canon.as_deref()));
    Target {
        path,
        kb,
        rel,
        knowledge,
    }
}

/// `tool` is the agent's read tool: unlike a shell command, it may not look
/// into the knowledge base even in ranges.
fn read(
    event: &ToolEvent,
    outcome: &mut Outcome,
    raw: &str,
    cwd: Option<&Path>,
    whole: bool,
    tool: bool,
) {
    let target = locate(raw, cwd);
    let rtk = is_rtk_available();
    let mut access = Access {
        action: if whole {
            NavAction::WholeRead
        } else {
            NavAction::RangedRead
        },
        rel_path: target.rel.clone(),
        lines: None,
        covered: false,
        decision: NavDecision::None,
    };
    if target.knowledge {
        access.action = NavAction::KnowledgeRead;
        if whole || tool {
            access.decision = NavDecision::Deny;
            outcome.verdict = Verdict::Deny(knowledge_deny_text(rtk));
        }
    }
    let Some(kb) = &target.kb else {
        outcome.accesses.push(access);
        return;
    };
    outcome.root.get_or_insert_with(|| kb.root.clone());
    // The id comes from a file of the repository and ends up in a shell command.
    let listed = target
        .rel
        .as_deref()
        .zip(kb.index.as_ref())
        .and_then(|(rel, index)| exact_subsystem(index, rel))
        .filter(|id| validate_subsystem_id(id).is_ok());
    access.covered = listed.is_some();
    // An unlisted file gets no answer, so it is not read just to be counted.
    if whole && !target.knowledge && listed.is_some() {
        let content = read_bounded(&target.path);
        access.lines = content.as_deref().map(count_lines);
        if let (Some(id), Some(rel), Some(content), Some(lines)) =
            (listed, &target.rel, content, access.lines)
        {
            if let Some((mode, min_lines)) = mode_for(event.agent, &kb.root) {
                // Refusing a file with an empty outline leads nowhere.
                if lines > min_lines && mode != GuardMode::Off && has_outline(&target.path, content)
                {
                    // After a `cd` the shell may stay where the file was read.
                    let elsewhere =
                        !same_dir(event.cwd.as_deref(), &kb.root) || !same_dir(cwd, &kb.root);
                    let root = elsewhere.then(|| kb.root.to_string_lossy().into_owned());
                    let command = outline_command(rtk, id, root.as_deref(), Some(rel));
                    let text = large_file_text(lines, id, &command);
                    let decision = match mode {
                        GuardMode::Deny => NavDecision::Deny,
                        _ => NavDecision::Hint,
                    };
                    // Antigravity has no hint, so none is given and none recorded.
                    let said = match (decision, event.agent) {
                        (NavDecision::Hint, Agent::Antigravity) => NavDecision::None,
                        _ => decision,
                    };
                    access.decision = said;
                    match (&outcome.verdict, mode) {
                        (Verdict::Deny(_), _) => {}
                        (_, GuardMode::Deny) => outcome.verdict = Verdict::Deny(text),
                        (Verdict::Silent, _) => outcome.verdict = Verdict::Hint(text),
                        _ => {}
                    }
                }
            }
        }
    }
    outcome.accesses.push(access);
}

fn edit(outcome: &mut Outcome, raw: &str, cwd: Option<&Path>) {
    if !record::enabled(cwd) {
        return;
    }
    let target = locate(raw, cwd);
    let Some(kb) = &target.kb else { return };
    outcome.root.get_or_insert_with(|| kb.root.clone());
    let covered = target
        .rel
        .as_deref()
        .zip(kb.index.as_ref())
        .is_some_and(|(rel, index)| exact_subsystem(index, rel).is_some());
    outcome.accesses.push(Access {
        action: NavAction::Edit,
        rel_path: target.rel,
        lines: None,
        covered,
        decision: NavDecision::None,
    });
}

/// A call that names no file. It only matters to the log, so with telemetry off
/// the knowledge base is not even looked for.
fn other(outcome: &mut Outcome, cwd: Option<&Path>, action: NavAction) {
    let Some(dir) = cwd.filter(|_| record::enabled(cwd)) else {
        return;
    };
    let Some(kb) = find_knowledge_base(dir, None, Some(dir)) else {
        return;
    };
    outcome.root.get_or_insert_with(|| kb.root.clone());
    outcome.accesses.push(Access {
        action,
        rel_path: None,
        lines: None,
        covered: false,
        decision: NavDecision::None,
    });
}

/// The guard mode and threshold for this agent; `None`, and so silence, when the
/// configuration cannot be read.
fn mode_for(agent: Agent, root: &Path) -> Option<(GuardMode, usize)> {
    let hooks = Config::load(Some(root), &CliOverrides::default())
        .ok()?
        .hooks;
    let own = match agent {
        Agent::Claude => hooks.claude_code,
        Agent::Antigravity => hooks.antigravity,
    };
    Some((own.guard, own.min_lines))
}

fn same_dir(dir: Option<&Path>, root: &Path) -> bool {
    dir.is_some_and(|dir| {
        dir == root || std::fs::canonicalize(dir).ok() == std::fs::canonicalize(root).ok()
    })
}

const MAX_READ_BYTES: u64 = 8 * 1024 * 1024;

fn read_bounded(path: &Path) -> Option<Vec<u8>> {
    // Special files would block the hook or never end, huge ones outlast its timeout.
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_READ_BYTES {
        return None;
    }
    std::fs::read(path).ok()
}

fn count_lines(bytes: &[u8]) -> usize {
    let newlines = bytes.iter().filter(|b| **b == b'\n').count();
    newlines + usize::from(bytes.last().is_some_and(|b| *b != b'\n'))
}

fn has_outline(path: &Path, content: Vec<u8>) -> bool {
    String::from_utf8(content).ok().is_some_and(|text| {
        let ext = lang_ext_of_content(path, &text);
        !ext.is_empty() && has_code_outline(&text, &ext)
    })
}
