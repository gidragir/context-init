//! The files of the plugin. `hooks/run.sh` must never change what an agent is
//! allowed to do when the binary is missing, old or broken.

#![cfg(unix)]

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const NOT_INSTALLED: &str =
    "context-init is not installed. Install it: cargo binstall context-init";

fn wrapper() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("hooks/run.sh")
}

fn min_version() -> String {
    let text = fs::read_to_string(wrapper()).unwrap();
    let line = text
        .lines()
        .find_map(|l| l.strip_prefix("MIN_VERSION=\""))
        .expect("MIN_VERSION line");
    line.trim_end_matches('"').to_string()
}

struct Stub {
    dir: PathBuf,
}

impl Stub {
    /// A sandbox whose `bin/` holds a `context-init` running `body`, if any.
    fn new(tag: &str, body: Option<&str>) -> Self {
        let dir = std::env::temp_dir().join(format!("ci_plugin_{tag}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("bin")).unwrap();
        fs::create_dir_all(dir.join("indexed/.context-init/knowledge")).unwrap();
        fs::create_dir_all(dir.join("plain")).unwrap();
        if let Some(body) = body {
            let path = dir.join("bin/context-init");
            fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        Self { dir }
    }

    /// Runs `run.sh <event> claude` for the project, returning its stdout. The
    /// wrapper must always exit 0.
    fn run(&self, event: &str, project: &str, claude_dir: bool) -> String {
        self.run_as("claude", event, project, claude_dir)
    }

    fn run_as(&self, harness: &str, event: &str, project: &str, claude_dir: bool) -> String {
        let project = self.dir.join(project);
        let mut cmd = Command::new("/bin/sh");
        cmd.arg(wrapper())
            .args([event, harness])
            .env("PATH", self.dir.join("bin"))
            .env_remove("CLAUDE_PROJECT_DIR")
            .current_dir(&self.dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if claude_dir {
            cmd.env("CLAUDE_PROJECT_DIR", &project);
        } else {
            cmd.current_dir(&project);
        }
        let mut child = cmd.spawn().unwrap();
        // The wrapper may exit without reading: a broken pipe is not a failure.
        let _ = child.stdin.take().unwrap().write_all(b"{\"a\":1}");
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(0), "{event}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    }
}

impl Drop for Stub {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn check(stub: &Stub, guard: &str, indexed: &str) {
    assert_eq!(stub.run("guard", "indexed", true), guard);
    assert_eq!(stub.run("subagent-start", "indexed", true), guard);
    for claude_dir in [true, false] {
        assert_eq!(stub.run("session-start", "indexed", claude_dir), indexed);
        assert_eq!(stub.run("session-start", "plain", claude_dir), "");
    }
}

#[test]
fn wrapper_without_the_binary_only_says_so_at_session_start() {
    check(
        &Stub::new("absent", None),
        "",
        &format!("{NOT_INSTALLED}\n"),
    );
}

#[test]
fn wrapper_with_an_old_binary_only_asks_to_update() {
    let notice = format!(
        "context-init is too old for this plugin. Update to >= {}: cargo binstall context-init\n",
        min_version()
    );
    check(&Stub::new("old", Some("echo usage; exit 2")), "", &notice);
}

#[test]
fn wrapper_swallows_every_other_failure() {
    for (tag, body) in [
        ("fail", "exit 1"),
        ("panic", "exit 101"),
        ("partial", "echo '{\"decision\":\"deny\"}'; exit 1"),
        ("signal", "kill -KILL $$"),
    ] {
        check(&Stub::new(tag, Some(body)), "", "");
    }
}

#[test]
fn wrapper_passes_the_answer_of_the_binary_through() {
    // The stub checks the arguments and that stdin reaches it.
    let body = "[ \"$1 $3 $4\" = 'hook --harness claude' ] || exit 1\n\
                [ \"$2\" = session-start ] && exit 0\n\
                read -r line; [ \"$line\" = '{\"a\":1}' ] || exit 1\n\
                echo '{\"ok\":true}'";
    check(&Stub::new("ok", Some(body)), "{\"ok\":true}\n", "");
}

const AGY_ALLOW: &str = "{\"decision\":\"allow\"}\n";

#[test]
fn wrapper_always_gives_antigravity_a_decision_on_a_read() {
    for (tag, body) in [
        ("agy_absent", None),
        ("agy_old", Some("exit 2")),
        ("agy_fail", Some("echo half; exit 1")),
        ("agy_silent", Some("exit 0")),
    ] {
        let stub = Stub::new(tag, body);
        assert_eq!(
            stub.run_as("agy", "guard", "indexed", false),
            AGY_ALLOW,
            "{tag}"
        );
    }
    let stub = Stub::new("agy_deny", Some("echo '{\"decision\":\"deny\"}'"));
    assert_eq!(
        stub.run_as("agy", "guard", "indexed", false),
        "{\"decision\":\"deny\"}\n"
    );
}

fn read_json(path: &str) -> serde_json::Value {
    let full = Path::new(env!("CARGO_MANIFEST_DIR")).join(path);
    let text = fs::read_to_string(&full).unwrap_or_else(|e| panic!("{path}: {e}"));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{path}: {e}"))
}

#[test]
fn plugin_manifests_agree() {
    let claude = read_json(".claude-plugin/plugin.json");
    let agy = read_json(".antigravity-plugin/plugin.json");
    assert_eq!(claude["version"], agy["version"]);
    for manifest in [&claude, &agy] {
        assert_eq!(manifest["name"], "context-init");
    }
    let market = read_json(".claude-plugin/marketplace.json");
    assert_eq!(market["name"], "context-init");
    assert_eq!(market["plugins"][0]["name"], "context-init");
    assert_eq!(market["plugins"][0]["source"], "./");
    assert_eq!(
        claude["mcpServers"]["context-init"]["args"],
        serde_json::json!(["mcp", "${CLAUDE_PROJECT_DIR}"])
    );
    assert_eq!(
        read_json("mcp_config.json")["mcpServers"]["context-init"]["args"],
        serde_json::json!(["mcp", "--require-path"])
    );
    // A root `.mcp.json` would add a second server for whoever opens this repo.
    assert!(!Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(".mcp.json")
        .exists());
}

#[test]
fn plugin_hooks_call_events_the_binary_knows() {
    let help = Command::new(env!("CARGO_BIN_EXE_context-init"))
        .args(["hook", "--help"])
        .output()
        .unwrap();
    let help = String::from_utf8(help.stdout).unwrap();
    let claude = read_json("hooks/hooks.json");
    let agy = read_json("hooks.json");
    let agy_reads = &agy["context-init"]["PreToolUse"];
    // `run.sh` answers "allow" for Antigravity: nothing but reads may reach it.
    assert_eq!(agy["context-init"].as_object().unwrap().len(), 2);
    assert_eq!(agy_reads.as_array().unwrap().len(), 1);
    assert_eq!(agy_reads[0]["matcher"], "^(read_file|view_file)$");

    let events = claude["hooks"].as_object().unwrap().values();
    for group in events
        .chain([agy_reads])
        .flat_map(|g| g.as_array().unwrap())
    {
        for hook in group["hooks"].as_array().unwrap() {
            let command = hook["command"].as_str().unwrap();
            let (_, args) = command.split_once("run.sh").unwrap();
            let mut args = args.trim_start_matches('"').split_whitespace();
            let event = args.next().unwrap();
            assert!(matches!(args.next(), Some("claude" | "agy")), "{command}");
            let known = Command::new(env!("CARGO_BIN_EXE_context-init"))
                .args(["hook", event, "--help"])
                .output()
                .unwrap();
            assert!(known.status.success(), "{event}: {help}");
        }
    }
}

#[test]
fn skill_names_only_commands_from_the_table() {
    let skill = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("skills/context-init/SKILL.md"),
    )
    .unwrap();
    assert!(skill.starts_with("---\nname: context-init\n"), "{skill}");
    assert!(
        !skill.contains("rtk "),
        "rtk belongs to a host, not to the plugin"
    );
    let commands: Vec<&str> = skill
        .split('`')
        .skip(1)
        .step_by(2)
        .filter(|code| code.starts_with("context-init "))
        .collect();
    assert!(commands.len() >= 4, "{commands:?}");
    for used in commands {
        let word = used.split_whitespace().nth(1).unwrap();
        assert!(
            ci_core::guidance::COMMANDS
                .iter()
                .any(|c| c.cli.split_whitespace().nth(1) == Some(word)),
            "{used}"
        );
    }
}
