//! Fields of a hook payload, as Claude Code and Antigravity send them.

use serde_json::Value;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Agent {
    Claude,
    Antigravity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AgentRole {
    Main,
    Subagent,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ToolAction {
    Read {
        path: String,
        whole: bool,
    },
    Shell {
        command: String,
        cwd: Option<PathBuf>,
    },
    Search,
    Edit {
        path: String,
    },
    Navigation,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ToolEvent {
    pub agent: Agent,
    pub session: Option<String>,
    pub subagent: Option<String>,
    pub role: AgentRole,
    pub agent_type: Option<String>,
    pub call: Option<String>,
    pub cwd: Option<PathBuf>,
    pub action: ToolAction,
}

/// `None` when the payload names no tool call.
pub(super) fn parse_event(raw: &str, agent: Agent) -> Option<ToolEvent> {
    let v: Value = serde_json::from_str(raw.trim()).ok()?;
    let (name, args) = match agent {
        Agent::Claude => (v.get("tool_name")?, v.get("tool_input")),
        Agent::Antigravity => (v.pointer("/toolCall/name")?, v.pointer("/toolCall/args")),
    };
    let name = name.as_str()?;
    let text = |keys: &[&str]| {
        keys.iter()
            .find_map(|k| args?.get(k)?.as_str())
            .map(str::to_string)
    };
    let has = |keys: &[&str]| {
        keys.iter()
            .any(|k| args.and_then(|a| a.get(k)).is_some_and(|x| !x.is_null()))
    };
    let top = |pointer: &str| {
        v.pointer(pointer)
            .and_then(Value::as_str)
            .map(str::to_string)
    };

    let action = match name {
        // Claude Code's `Read`, Antigravity's `view_file` and their relatives.
        "Read" | "view_file" | "read_file" => ToolAction::Read {
            path: text(&["file_path", "AbsolutePath", "Path", "path"])?,
            whole: !has(&[
                "offset",
                "limit",
                "pages",
                "StartLine",
                "EndLine",
                "ByteOffset",
            ]),
        },
        "Bash" | "run_command" => ToolAction::Shell {
            command: text(&["command", "CommandLine"])?,
            cwd: text(&["Cwd"]).map(PathBuf::from),
        },
        "Grep" | "Glob" | "grep_search" | "find_by_name" | "codebase_search" => ToolAction::Search,
        "Edit"
        | "Write"
        | "MultiEdit"
        | "NotebookEdit"
        | "write_to_file"
        | "replace_file_content"
        | "multi_replace_file_content"
        | "write_file"
        | "edit_file" => ToolAction::Edit {
            path: text(&[
                "file_path",
                "notebook_path",
                "TargetFile",
                "AbsolutePath",
                "Path",
            ])?,
        },
        "call_mcp_tool" => mcp_action(&text(&["ToolName", "toolName"]).unwrap_or_default()),
        _ => match name.rsplit_once("__") {
            Some((server, tool)) if server.ends_with("context-init") => mcp_action(tool),
            _ => ToolAction::Other,
        },
    };

    // Antigravity marks a subagent by a conversation of its own under the root one.
    let root_conversation = top("/rootConversationId");
    let subagent = top("/agent_id").or_else(|| {
        let own = top("/conversationId")?;
        (root_conversation.as_ref().is_some_and(|root| *root != own)).then_some(own)
    });
    Some(ToolEvent {
        agent,
        session: top("/session_id").or_else(|| top("/conversationId")),
        role: match (&subagent, agent) {
            (Some(_), _) => AgentRole::Subagent,
            (None, Agent::Claude) => AgentRole::Main,
            (None, Agent::Antigravity) if root_conversation.is_some() => AgentRole::Main,
            (None, Agent::Antigravity) => AgentRole::Unknown,
        },
        subagent,
        agent_type: top("/agent_type"),
        call: top("/tool_use_id").or_else(|| top("/toolCall/id")),
        cwd: extract_cwd_hint(&v),
        action,
    })
}

/// The calls that answer a question about the code, as opposed to upkeep.
fn mcp_action(tool: &str) -> ToolAction {
    match tool {
        "context_pack" | "context_search" | "context_get_subsystem" | "context_get_subsystems" => {
            ToolAction::Navigation
        }
        _ => ToolAction::Other,
    }
}

pub(super) fn extract_target_path(v: &Value) -> Option<String> {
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

pub(super) fn extract_cwd_hint(v: &Value) -> Option<PathBuf> {
    let candidates = [v.get("cwd"), v.pointer("/workspacePaths/0")];
    candidates
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::trim)
        .find(|s| !s.is_empty())
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claude(tool: &str, input: serde_json::Value) -> ToolEvent {
        let raw = serde_json::json!({"session_id": "s", "tool_name": tool, "tool_input": input});
        parse_event(&raw.to_string(), Agent::Claude).unwrap()
    }

    #[test]
    fn parse_event_tells_whole_reads_from_ranged_ones() {
        let whole = |v| match claude("Read", v).action {
            ToolAction::Read { whole, .. } => whole,
            other => panic!("{other:?}"),
        };
        assert!(whole(serde_json::json!({"file_path": "a"})));
        assert!(!whole(serde_json::json!({"file_path": "a", "offset": 5})));
        assert!(!whole(serde_json::json!({"file_path": "a", "limit": 5})));
    }

    #[test]
    fn parse_event_names_roles_and_navigation() {
        let raw = r#"{"agent_id":"a","agent_type":"Explore","tool_name":"mcp__plugin_context-init_context-init__context_pack"}"#;
        let event = parse_event(raw, Agent::Claude).unwrap();
        assert_eq!(event.role, AgentRole::Subagent);
        assert_eq!(event.action, ToolAction::Navigation);
        for (tool, action) in [
            ("mcp__context-init__context_search", ToolAction::Navigation),
            ("mcp__context-init__context_check", ToolAction::Other),
            ("mcp__other__context_pack", ToolAction::Other),
        ] {
            assert_eq!(claude(tool, serde_json::json!({})).action, action, "{tool}");
        }
        let agy = r#"{"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"context-init","ToolName":"context_pack"}}}"#;
        let event = parse_event(agy, Agent::Antigravity).unwrap();
        assert_eq!(event.role, AgentRole::Unknown);
        assert_eq!(event.action, ToolAction::Navigation);
        for (root, role) in [("c", AgentRole::Main), ("r", AgentRole::Subagent)] {
            let raw = serde_json::json!({
                "conversationId": "c", "rootConversationId": root,
                "toolCall": {"name": "read_file", "args": {"Path": "a", "ByteOffset": 4}},
            });
            let event = parse_event(&raw.to_string(), Agent::Antigravity).unwrap();
            assert_eq!(event.role, role);
            assert!(matches!(
                event.action,
                ToolAction::Read { whole: false, .. }
            ));
        }
        assert_eq!(parse_event("", Agent::Claude), None);
        assert_eq!(parse_event("{", Agent::Antigravity), None);
    }
}
