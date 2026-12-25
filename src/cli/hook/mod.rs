//! `hook <event>`: low-latency lifecycle hooks for Claude Code and Antigravity.

mod event;
mod guard;
mod record;
mod shell;
mod target;

use anyhow::Result;
use clap::{Args, Subcommand, ValueEnum};
use serde_json::{Map, Value};
use std::io::{IsTerminal, Read, Write};
use std::path::Path;
use std::process::ExitCode;

use ci_core::config::is_rtk_available;
use ci_core::guidance::subagent_start_text;
use event::{extract_cwd_hint, extract_target_path};
use target::{
    canonicalize_best_effort, check_known_knowledge_path, clean_lexical_path, clean_path,
    find_knowledge_base, resolve_subsystem_for_target, resolve_target_path,
};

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
    /// Before a tool call: refuse or hint at reads the knowledge base replaces
    Guard(EventArgs),
    /// Session start: adds no text to the context
    SessionStart(EventArgs),
    /// Subagent start: point the subagent at the knowledge base
    #[command(hide = true)]
    SubagentStart(EventArgs),
}

#[derive(Args, Debug, Clone, Default)]
pub struct EventArgs {
    /// Agent that sent the event
    #[arg(long, value_enum, default_value_t = HookHarness::Auto)]
    pub harness: HookHarness,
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
        HookEvent::SessionStart(_) => return Ok(ExitCode::SUCCESS),
        HookEvent::SubagentStart(_) => return Ok(subagent_start()),
        HookEvent::Guard(args) => return Ok(guard::run(args.harness, &read_stdin_if_piped())),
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

/// Writes nothing outside a project with a knowledge base. A hook must not fail
/// the agent, so whatever goes wrong here ends in silence.
fn subagent_start() -> ExitCode {
    let value = serde_json::from_str::<Value>(read_stdin_if_piped().trim()).ok();
    let cwd = value
        .as_ref()
        .and_then(extract_cwd_hint)
        .or_else(|| std::env::current_dir().ok());
    let kb = cwd
        .as_deref()
        .and_then(|dir| find_knowledge_base(dir, None, Some(dir)))
        .filter(|kb| kb.index.is_some());
    if let Some(kb) = kb {
        let at_root = cwd.as_deref().is_some_and(|dir| {
            dir == kb.root
                || std::fs::canonicalize(dir).ok() == std::fs::canonicalize(&kb.root).ok()
        });
        let root = (!at_root).then(|| kb.root.to_string_lossy().into_owned());
        let out = serde_json::json!({
            "hookSpecificOutput": {
                "hookEventName": "SubagentStart",
                "additionalContext": subagent_start_text(is_rtk_available(), root.as_deref()),
            }
        });
        let _ = writeln!(std::io::stdout().lock(), "{out}");
    }
    ExitCode::SUCCESS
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
            // "allow" would skip the user's permission prompt: only refusals are decisions.
            if !decision.allow {
                hook_out.insert(
                    "permissionDecision".to_string(),
                    Value::String("deny".to_string()),
                );
            }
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

#[cfg(test)]
mod tests {
    use super::*;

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
