//! End-to-end tests of the `hook` command.

mod support;

use std::fs;
use support::{central_indexes, stderr, stdout, Sandbox};

#[test]
fn cli_hook_pre_tool_use_resolves_subsystem_for_agy_and_claude() {
    let sb = Sandbox::new("hook_resolve");
    sb.write_fixture();
    let init = sb.run(&["init", ".", "--compact"]);
    assert!(init.status.success(), "{}{}", stdout(&init), stderr(&init));

    let api_file = sb.project().join("src/api/mod.rs");
    let agy_event = serde_json::json!({
        "conversationId": "conv-1",
        "workspacePaths": [sb.project()],
        "cwd": sb.project(),
        "hookEventName": "PreToolUse",
        "toolCall": {
            "id": "call-1",
            "name": "read_file",
            "args": { "Path": api_file }
        }
    })
    .to_string();

    // Also run from an unrelated cwd (like an Antigravity plugin dir) to verify file-path resolution.
    let out = sb.run_with_stdin(&sb.home(), &["hook", "pre-tool-use"], &agy_event);
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).expect("valid json");
    assert_eq!(v["decision"], "allow");
    assert_eq!(v["subsystem_id"], "src_api");

    let claude_event = serde_json::json!({
        "session_id": "sess-1",
        "cwd": sb.project(),
        "hook_event_name": "PreToolUse",
        "tool_name": "Read",
        "tool_input": { "file_path": api_file }
    })
    .to_string();
    let out = sb.run_with_stdin(&sb.project(), &["hook", "pre-tool-use"], &claude_event);
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).expect("valid json");
    assert_eq!(v["subsystem_id"], "src_api");
    assert_eq!(v["hookSpecificOutput"]["hookEventName"], "PreToolUse");
    assert_eq!(v["hookSpecificOutput"]["permissionDecision"], "allow");
    assert!(
        v["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .is_some_and(|s| s.contains("src_api")),
        "{v}"
    );

    // Central storage projects must also resolve subsystem_id.
    let sb_central = Sandbox::new("hook_resolve_central");
    sb_central.write_fixture();
    fs::write(
        sb_central.project().join(".context-init.toml"),
        "storage = \"central\"\n",
    )
    .unwrap();
    assert!(sb_central.run(&["init", ".", "--compact"]).status.success());
    let central_event = serde_json::json!({
        "cwd": sb_central.project(),
        "toolCall": {
            "name": "read_file",
            "args": { "Path": sb_central.project().join("src/engine/mod.rs") }
        }
    })
    .to_string();
    let out = sb_central.run_with_stdin(
        &sb_central.home(),
        &["hook", "pre-tool-use"],
        &central_event,
    );
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).expect("valid json");
    assert_eq!(v["decision"], "allow");
    assert_eq!(v["subsystem_id"], "src_engine");
}

#[test]
fn cli_hook_pre_tool_use_blocks_knowledge_paths_repo_and_central() {
    let sb = Sandbox::new("hook_block_kb");
    sb.write_fixture();
    assert!(sb.run(&["init", ".", "--compact"]).status.success());

    let kb_index = sb.project().join(".context-init/knowledge/L0_index.json");
    let kb_card = sb
        .project()
        .join(".context-init/knowledge/subsystems/src_api.md");
    let traversal = sb
        .project()
        .join("src/../.context-init/knowledge/L0_index.json");

    for path in [&kb_index, &kb_card, &traversal] {
        let agy_event = serde_json::json!({
            "toolCall": { "name": "read_file", "args": { "Path": path } }
        })
        .to_string();
        let out = sb.run_with_stdin(&sb.project(), &["hook", "pre-tool-use"], &agy_event);
        assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
        let v: serde_json::Value = serde_json::from_str(&stdout(&out)).expect("valid json");
        assert_eq!(v["decision"], "deny", "expected deny for {path:?}: {v}");

        let claude_event = serde_json::json!({
            "tool_name": "Read",
            "tool_input": { "file_path": path }
        })
        .to_string();
        let out = sb.run_with_stdin(&sb.project(), &["hook", "pre-tool-use"], &claude_event);
        assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
        let v: serde_json::Value = serde_json::from_str(&stdout(&out)).expect("valid json");
        assert_eq!(
            v["hookSpecificOutput"]["permissionDecision"], "deny",
            "expected deny for {path:?}: {v}"
        );
    }

    // Config file .context-init.toml is NOT inside knowledge/ and must remain allowed.
    let toml_event = serde_json::json!({
        "file_path": sb.project().join(".context-init.toml")
    })
    .to_string();
    let out = sb.run_with_stdin(&sb.project(), &["hook", "pre-tool-use"], &toml_event);
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).expect("valid json");
    assert_eq!(v["decision"], "allow");

    // Central storage knowledge path must also be blocked.
    let sb_central = Sandbox::new("hook_block_central");
    sb_central.write_fixture();
    fs::write(
        sb_central.project().join(".context-init.toml"),
        "storage = \"central\"\n",
    )
    .unwrap();
    assert!(sb_central.run(&["init", ".", "--compact"]).status.success());
    let central_idx = central_indexes(&sb_central.data_home())
        .into_iter()
        .next()
        .expect("central index");
    let central_event = serde_json::json!({
        "cwd": sb_central.project(),
        "toolCall": { "name": "read_file", "args": { "Path": central_idx } }
    })
    .to_string();
    let out = sb_central.run_with_stdin(
        &sb_central.project(),
        &["hook", "pre-tool-use"],
        &central_event,
    );
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).expect("valid json");
    assert_eq!(v["decision"], "deny", "expected central deny: {v}");
}

#[test]
fn cli_hook_pre_tool_use_fails_open_on_invalid_or_empty_stdin() {
    let sb = Sandbox::new("hook_fail_open");
    for payload in ["", "not json", "{}"] {
        let out = sb.run_with_stdin(&sb.project(), &["hook", "pre-tool-use"], payload);
        assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
        let v: serde_json::Value = serde_json::from_str(&stdout(&out)).expect("valid json");
        assert_eq!(v["decision"], "allow");
    }
}
