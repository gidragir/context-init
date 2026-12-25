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
    // Claude Code keeps asking the user: the hook only adds context.
    assert!(
        v["hookSpecificOutput"]["permissionDecision"].is_null(),
        "{v}"
    );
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

/// A `PATH` holding only the named stubs, so that whether `rtk` is found does
/// not depend on the machine running the tests.
fn path_with(sb: &Sandbox, name: &str, programs: &[&str]) -> std::ffi::OsString {
    let dir = sb.dir.join(name);
    fs::create_dir_all(&dir).unwrap();
    for program in programs {
        fs::write(dir.join(program), "").unwrap();
    }
    dir.into_os_string()
}

#[test]
fn cli_hook_session_start_adds_nothing_to_the_context() {
    let sb = Sandbox::new("hook_session_start");
    sb.write_fixture();
    let event = serde_json::json!({ "cwd": sb.project(), "session_id": "sess-a" }).to_string();
    let args = ["hook", "session-start", "--harness", "claude"];
    for initialised in [false, true] {
        if initialised {
            assert!(sb.run(&["init", ".", "--compact"]).status.success());
        }
        let out = sb.run_with_stdin(&sb.project(), &args, &event);
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
        assert_eq!(stdout(&out), "");
    }
}

#[test]
fn cli_hook_subagent_start_points_at_the_knowledge_base() {
    let sb = Sandbox::new("hook_subagent_start");
    sb.write_fixture();
    let args = ["hook", "subagent-start", "--harness", "claude"];
    let event = serde_json::json!({ "cwd": sb.project().join("src/api") }).to_string();

    let out = sb.run_with_stdin(&sb.project(), &args, &event);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(stdout(&out), "", "no knowledge base yet");

    assert!(sb.run(&["init", ".", "--compact"]).status.success());
    for (name, programs, rtk) in [("plain", &[][..], false), ("with_rtk", &["rtk"][..], true)] {
        let path = path_with(&sb, name, programs);
        let event = serde_json::json!({ "cwd": sb.project() }).to_string();
        // The event's `cwd` wins over the directory the hook was started in.
        let out = sb.run_with_env(&sb.home(), &args, &event, &[("PATH", &path)]);
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
        let v: serde_json::Value = serde_json::from_str(&stdout(&out)).expect("valid json");
        assert_eq!(v["hookSpecificOutput"]["hookEventName"], "SubagentStart");
        assert_eq!(
            v["hookSpecificOutput"]["additionalContext"],
            ci_core::guidance::subagent_start_text(rtk, None)
        );
    }
}

#[cfg(unix)]
#[test]
fn cli_hook_subagent_start_names_the_root_when_the_agent_is_elsewhere() {
    let sb = Sandbox::new("hook_subagent_root");
    let root = sb.dir.join("it's a project");
    sb.write_fixture_in(&root);
    assert!(sb
        .run_in(&root, &["init", ".", "--compact"])
        .status
        .success());
    let inside = root.join("src/api");
    let args = ["hook", "subagent-start", "--harness", "claude"];
    let path = path_with(&sb, "plain", &[]);
    let context = |cwd: &std::path::Path| {
        let event = serde_json::json!({ "cwd": cwd }).to_string();
        let out = sb.run_with_env(&sb.home(), &args, &event, &[("PATH", &path)]);
        let v: serde_json::Value = serde_json::from_str(&stdout(&out)).expect("valid json");
        v["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
            .to_string()
    };

    assert_eq!(
        context(&root),
        ci_core::guidance::subagent_start_text(false, None)
    );
    let text = context(&inside);
    let command = text
        .lines()
        .find_map(|l| l.split_once(": context-init search "))
        .map(|(_, rest)| format!("context-init search {rest}"))
        .unwrap_or_else(|| panic!("{text}"))
        .replace("\"<query>\"", "run_api");
    // The command must work as written from where the agent stands.
    let bin = std::path::Path::new(env!("CARGO_BIN_EXE_context-init"));
    let out = std::process::Command::new("/bin/sh")
        .args(["-c", &command])
        .current_dir(&inside)
        .env("PATH", bin.parent().unwrap())
        .env("HOME", sb.home())
        .env("XDG_CONFIG_HOME", sb.home().join(".config"))
        .env("XDG_DATA_HOME", sb.data_home())
        .output()
        .unwrap();
    assert!(out.status.success(), "{command}: {}", stderr(&out));
    assert!(stdout(&out).contains("src_api"), "{}", stdout(&out));
}

#[test]
fn cli_hook_unknown_event_exits_with_usage_error() {
    let sb = Sandbox::new("hook_unknown_event");
    let out = sb.run_with_stdin(&sb.project(), &["hook", "nope"], "{}");
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn cli_hook_pre_tool_use_never_grants_claude_permission() {
    let sb = Sandbox::new("hook_no_grant");
    sb.write_fixture();
    for event in [
        r#"{"tool_name":"Bash","tool_input":{"command":"rm -rf ./x"}}"#,
        r#"{"tool_name":"Read","tool_input":{"file_path":"Cargo.toml"}}"#,
    ] {
        let out = sb.run_with_stdin(
            &sb.project(),
            &["hook", "pre-tool-use", "--harness", "claude"],
            event,
        );
        assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
        assert!(!stdout(&out).contains("allow"), "{}", stdout(&out));
    }
}
