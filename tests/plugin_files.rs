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
        let project = self.dir.join(project);
        let mut cmd = Command::new("/bin/sh");
        cmd.arg(wrapper())
            .args([event, "claude"])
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
