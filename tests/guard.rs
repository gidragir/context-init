//! End-to-end tests of `hook guard`.

mod support;

use std::fs;
use std::path::Path;
use support::{stderr, stdout, Sandbox};

const CARD: &str = ".context-init/knowledge/L0_index.md";

/// A project with a knowledge base: `big.rs` (201 lines), `edge.rs` (200) and `big.md` (500).
fn project(tag: &str, guard: &str) -> Sandbox {
    let sb = Sandbox::new(tag);
    sb.write_fixture();
    let root = sb.project();
    fs::write(root.join("src/api/big.rs"), code(201)).unwrap();
    fs::write(root.join("src/api/edge.rs"), code(200)).unwrap();
    fs::write(root.join("big.md"), "line\n".repeat(500)).unwrap();
    let init = sb.run(&["init", ".", "--compact"]);
    assert!(init.status.success(), "{}{}", stdout(&init), stderr(&init));
    let config = sb.home().join(".config/context-init");
    fs::create_dir_all(&config).unwrap();
    fs::write(
        config.join("config.toml"),
        format!(
            "[hooks.claude-code]\nguard = \"{guard}\"\n[hooks.antigravity]\nguard = \"{guard}\"\n"
        ),
    )
    .unwrap();
    sb
}

fn code(lines: usize) -> String {
    let mut text = "pub fn big_symbol() {}\n".to_string();
    text.push_str(&"// x\n".repeat(lines - 1));
    text
}

fn claude(cwd: &Path, tool: &str, input: serde_json::Value) -> String {
    serde_json::json!({
        "session_id": "sess-a", "cwd": cwd, "hook_event_name": "PreToolUse",
        "tool_use_id": "call-1", "tool_name": tool, "tool_input": input,
    })
    .to_string()
}

fn agy(cwd: &Path, tool: &str, args: serde_json::Value) -> String {
    serde_json::json!({
        "conversationId": "conv-a", "workspacePaths": [cwd],
        "toolCall": { "name": tool, "args": args },
    })
    .to_string()
}

fn guard(sb: &Sandbox, harness: &str, event: &str) -> String {
    let out = sb.run_with_stdin(&sb.home(), &["hook", "guard", "--harness", harness], event);
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    let text = stdout(&out);
    assert!(!text.contains("allow"), "{text}");
    text
}

/// What the agent is told: `("deny" | "hint", text)`, or `None` for silence.
fn said(harness: &str, output: &str) -> Option<(&'static str, String)> {
    if output.trim().is_empty() {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(output).expect("json");
    if harness == "agy" {
        assert_eq!(v["decision"], "deny", "{v}");
        return Some(("deny", v["reason"].as_str().unwrap().to_string()));
    }
    let out = &v["hookSpecificOutput"];
    assert_eq!(out["hookEventName"], "PreToolUse", "{v}");
    Some(match out["permissionDecision"].as_str() {
        Some("deny") => (
            "deny",
            out["permissionDecisionReason"]
                .as_str()
                .unwrap()
                .to_string(),
        ),
        None => (
            "hint",
            out["additionalContext"].as_str().unwrap().to_string(),
        ),
        other => panic!("{other:?}"),
    })
}

enum Call<'a> {
    Read(&'a str),
    Range(&'a str),
    Shell(&'a str),
}

fn run(sb: &Sandbox, harness: &str, call: &Call) -> Option<(&'static str, String)> {
    let root = sb.project();
    let event = match (harness, call) {
        ("claude", Call::Read(f)) => claude(
            &root,
            "Read",
            serde_json::json!({"file_path": root.join(f)}),
        ),
        ("claude", Call::Range(f)) => claude(
            &root,
            "Read",
            serde_json::json!({"file_path": root.join(f), "offset": 1, "limit": 10}),
        ),
        ("claude", Call::Shell(c)) => claude(&root, "Bash", serde_json::json!({"command": c})),
        (_, Call::Read(f)) => agy(
            &root,
            "view_file",
            serde_json::json!({"AbsolutePath": root.join(f)}),
        ),
        (_, Call::Range(f)) => agy(
            &root,
            "view_file",
            serde_json::json!({"AbsolutePath": root.join(f), "StartLine": 1, "EndLine": 10}),
        ),
        (_, Call::Shell(c)) => agy(
            &root,
            "run_command",
            serde_json::json!({"CommandLine": c, "Cwd": root}),
        ),
    };
    said(harness, &guard(sb, harness, &event))
}

#[test]
fn guard_decides_on_whole_reads_of_large_files() {
    for mode in ["deny", "hint", "off"] {
        let sb = project(&format!("guard_large_{mode}"), mode);
        for harness in ["claude", "agy"] {
            let expected = match (mode, harness) {
                ("deny", _) => Some("deny"),
                ("hint", "claude") => Some("hint"),
                _ => None,
            };
            for call in [
                Call::Read("src/api/big.rs"),
                Call::Shell("cat src/api/big.rs"),
                Call::Shell("cd src/api && cat big.rs"),
                Call::Shell("cat src/api/edge.rs src/api/big.rs"),
            ] {
                let got = run(&sb, harness, &call);
                assert_eq!(
                    got.as_ref().map(|g| g.0),
                    expected,
                    "{mode} {harness} {got:?}"
                );
                if let Some((_, text)) = got {
                    assert!(text.starts_with("201 lines, subsystem src_api."), "{text}");
                    assert!(text.contains("--toc --files src/api/big.rs"), "{text}");
                    // The same call gets the same answer.
                    assert_eq!(run(&sb, harness, &call).unwrap().1, text);
                }
            }
            for call in [
                Call::Range("src/api/big.rs"),
                Call::Shell("sed -n '1,50p' src/api/big.rs"),
                Call::Read("src/api/edge.rs"),
                Call::Read("big.md"),
                Call::Read("../outside.rs"),
                Call::Read("src/api/unlisted.rs"),
            ] {
                assert_eq!(run(&sb, harness, &call), None, "{mode} {harness}");
            }
        }
    }
}

#[test]
fn guard_refuses_direct_reads_of_the_knowledge_base_in_every_mode() {
    for mode in ["deny", "hint", "off"] {
        let sb = project(&format!("guard_kb_{mode}"), mode);
        for harness in ["claude", "agy"] {
            let cat = format!("cat {CARD}");
            for call in [Call::Read(CARD), Call::Range(CARD), Call::Shell(&cat)] {
                let (kind, text) = run(&sb, harness, &call).expect("refusal");
                assert_eq!(kind, "deny");
                assert!(
                    text.contains(".context-init/knowledge/ is forbidden"),
                    "{text}"
                );
            }
            let sed = format!("sed -n 1,5p {CARD}");
            for call in [
                Call::Shell("rg x .context-init/knowledge"),
                Call::Shell("git log -- .context-init/knowledge"),
                Call::Shell(&sed),
                Call::Shell("rm -rf ./x"),
                Call::Shell("cat $F"),
            ] {
                assert_eq!(run(&sb, harness, &call), None, "{mode} {harness}");
            }
        }
    }
}

#[test]
fn guard_is_silent_on_input_it_cannot_read() {
    let sb = project("guard_junk", "deny");
    for harness in ["claude", "agy"] {
        for junk in ["", "{", "null", "[]", "{\"tool_name\":7}"] {
            assert_eq!(guard(&sb, harness, junk), "");
        }
    }
}

#[test]
fn guard_hints_claude_by_default() {
    let sb = project("guard_default", "hint");
    fs::remove_file(sb.home().join(".config/context-init/config.toml")).unwrap();
    let call = Call::Read("src/api/big.rs");
    assert_eq!(run(&sb, "claude", &call).unwrap().0, "hint");
    assert_eq!(run(&sb, "agy", &call), None);
}

#[test]
fn guard_survives_a_broken_config() {
    let sb = project("guard_broken", "deny");
    fs::write(
        sb.home().join(".config/context-init/config.toml"),
        "[hooks.claude-code]\nguard = 5\n",
    )
    .unwrap();
    assert_eq!(run(&sb, "claude", &Call::Shell("cat src/api/big.rs")), None);
    assert_eq!(run(&sb, "claude", &Call::Read(CARD)).unwrap().0, "deny");
}

/// The command a refusal offers, run by a shell from `cwd`, must work as written.
#[cfg(unix)]
fn run_offered(sb: &Sandbox, cwd: &Path, text: &str) -> String {
    let rest = text
        .split_once("Outline with line numbers: ")
        .and_then(|(_, r)| r.split_once(". Then read"))
        .unwrap_or_else(|| panic!("{text}"))
        .0;
    let command = rest.strip_prefix("rtk ").unwrap_or(rest);
    let bin = std::path::PathBuf::from(env!("CARGO_BIN_EXE_context-init"));
    let out = std::process::Command::new("/bin/sh")
        .args(["-c", command])
        .current_dir(cwd)
        .env("PATH", bin.parent().unwrap())
        .env("HOME", sb.home())
        .env("XDG_CONFIG_HOME", sb.home().join(".config"))
        .env("XDG_DATA_HOME", sb.data_home())
        .output()
        .unwrap();
    assert!(out.status.success(), "{command}: {}", stderr(&out));
    stdout(&out)
}

#[cfg(unix)]
#[test]
fn guard_command_runs_for_odd_paths() {
    let sb = Sandbox::new("guard_odd");
    sb.write_fixture();
    let names = ["my file.rs", "it's.rs", "[id].rs", "a,b.rs"];
    for name in names {
        fs::write(sb.project().join("src/api").join(name), code(201)).unwrap();
    }
    assert!(sb.run(&["init", ".", "--compact"]).status.success());
    for name in names {
        let event = claude(
            &sb.project(),
            "Read",
            serde_json::json!({"file_path": sb.project().join("src/api").join(name)}),
        );
        let (_, text) = said("claude", &guard(&sb, "claude", &event)).expect(name);
        let outline = run_offered(&sb, &sb.project(), &text);
        assert!(outline.contains("big_symbol"), "{name}: {outline}");
    }
}

#[cfg(unix)]
#[test]
fn guard_command_names_the_right_root() {
    let sb = project("guard_root", "deny");
    let other = sb.dir.join("neighbour");
    fs::create_dir_all(&other).unwrap();
    for cwd in [sb.project().join("src"), other] {
        let event = claude(
            &cwd,
            "Read",
            serde_json::json!({"file_path": sb.project().join("src/api/big.rs")}),
        );
        let (_, text) = said("claude", &guard(&sb, "claude", &event)).expect("refusal");
        assert!(run_offered(&sb, &cwd, &text).contains("big_symbol"));
    }
}

fn navigation_log(sb: &Sandbox) -> String {
    let dir = sb.data_home().join("context-init/telemetry/navigation");
    fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| fs::read_to_string(e.path()).unwrap())
                .collect()
        })
        .unwrap_or_default()
}

fn enable_telemetry(sb: &Sandbox) {
    let path = sb.home().join(".config/context-init/config.toml");
    let text = fs::read_to_string(&path).unwrap();
    fs::write(path, format!("[telemetry]\nenabled = true\n{text}")).unwrap();
}

#[test]
fn guard_records_navigation_without_names_or_paths() {
    let sb = project("guard_record", "deny");
    run(&sb, "claude", &Call::Read("src/api/big.rs"));
    assert_eq!(navigation_log(&sb), "", "telemetry is off by default");

    enable_telemetry(&sb);
    run(&sb, "claude", &Call::Read("src/api/big.rs"));
    let log = navigation_log(&sb);
    assert_eq!(log.lines().count(), 1, "{log}");
    let event: serde_json::Value = serde_json::from_str(log.trim()).unwrap();
    assert_eq!(event["action"], "whole_read");
    assert_eq!(event["decision"], "deny");
    assert_eq!(event["lines"], 201);
    assert_eq!(event["covered"], true);
    assert_eq!(event["harness"], "claude-code");
    let root = sb.project().to_string_lossy().into_owned();
    for secret in ["big.rs", "src/", "cat ", "sess-a", root.as_str()] {
        assert!(!log.contains(secret), "{secret} in {log}");
    }

    run(
        &sb,
        "claude",
        &Call::Shell("cat src/api/big.rs src/api/edge.rs"),
    );
    let log = navigation_log(&sb);
    let events: Vec<serde_json::Value> = log
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(events.len(), 3, "{log}");
    assert_eq!(events[1]["call"], events[2]["call"]);
    assert_eq!(events[1]["target"], events[0]["target"]);

    let edit = claude(
        &sb.project(),
        "Edit",
        serde_json::json!({"file_path": sb.project().join("src/api/big.rs")}),
    );
    assert_eq!(guard(&sb, "claude", &edit), "");
    let log = navigation_log(&sb);
    let last: serde_json::Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
    assert_eq!(last["action"], "edit");
    assert_eq!(last["target"], events[0]["target"]);

    let report = sb.run(&["telemetry", "report"]);
    assert!(report.status.success(), "{}", stderr(&report));
    assert!(
        stdout(&report).contains("claude-code"),
        "{}",
        stdout(&report)
    );
}

#[test]
fn guard_answers_the_same_when_the_log_cannot_be_written() {
    let sb = project("guard_log_broken", "deny");
    enable_telemetry(&sb);
    let dir = sb.data_home().join("context-init/telemetry");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("navigation"), "not a directory").unwrap();
    assert_eq!(
        run(&sb, "claude", &Call::Read("src/api/big.rs")).unwrap().0,
        "deny"
    );
}

#[test]
#[ignore = "performance budget, run with --release"]
fn guard_p95_under_50ms_on_3000_files() {
    let sb = Sandbox::new("guard_perf");
    sb.write_fixture();
    for i in 0..3000 {
        let dir = sb.project().join(format!("src/m{}", i % 30));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(format!("f{i}.rs")), code(201)).unwrap();
    }
    assert!(sb.run(&["init", ".", "--compact"]).status.success());
    let event = claude(
        &sb.project(),
        "Read",
        serde_json::json!({"file_path": sb.project().join("src/m0/f0.rs")}),
    );
    let mut times: Vec<std::time::Duration> = (0..100)
        .map(|_| {
            let start = std::time::Instant::now();
            assert!(!guard(&sb, "claude", &event).is_empty());
            start.elapsed()
        })
        .collect();
    times.sort();
    eprintln!("guard p95: {:?}", times[94]);
    assert!(
        times[94] <= std::time::Duration::from_millis(50),
        "{:?}",
        times[94]
    );
}

#[test]
fn guard_never_repeats_an_id_that_could_run_a_command() {
    let sb = project("guard_evil_id", "deny");
    let index = sb.project().join(".context-init/knowledge/L0_index.json");
    let text = fs::read_to_string(&index).unwrap();
    fs::write(&index, text.replace("\"src_api\"", "\"a; touch PWNED #\"")).unwrap();
    assert_eq!(run(&sb, "claude", &Call::Read("src/api/big.rs")), None);
}

#[cfg(unix)]
#[test]
fn guard_command_runs_after_a_cd() {
    let sb = project("guard_cd", "deny");
    let event = claude(
        &sb.project(),
        "Bash",
        serde_json::json!({"command": "cd src/api && cat big.rs"}),
    );
    let (_, text) = said("claude", &guard(&sb, "claude", &event)).expect("refusal");
    // The shell may have stayed in the directory the command moved to.
    let elsewhere = sb.project().join("src/api");
    assert!(run_offered(&sb, &elsewhere, &text).contains("big_symbol"));
}

fn filled(head: &str, filler: &str) -> String {
    format!("{head}{}", filler.repeat(250))
}

/// A project whose subsystem `src_api` lists every one of `files`.
fn project_with(tag: &str, guard: &str, files: &[(&str, String)]) -> Sandbox {
    let sb = project(tag, guard);
    for (name, content) in files {
        fs::write(sb.project().join("src/api").join(name), content).unwrap();
    }
    let init = sb.run(&["init", ".", "--compact", "--force"]);
    assert!(init.status.success(), "{}{}", stdout(&init), stderr(&init));
    sb
}

/// What `pack --toc` prints for one file of `src_api`; it fails for an unlisted one.
fn toc(sb: &Sandbox, file: &str) -> String {
    let path = format!("src/api/{file}");
    let out = sb.run(&["pack", "src_api", "--toc", "--files", &path]);
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    stdout(&out)
}

#[test]
fn guard_answers_for_shell_and_sql_files_with_an_outline() {
    let shell = filled("#!/bin/sh\nrun_all() {\n  :\n}\n", "# x\n");
    let sql = filled("CREATE TABLE users (id int);\n", "-- x\n");
    let files = [
        ("run.sh", shell.clone(), "run_all"),
        ("run.bash", shell.clone(), "run_all"),
        ("run.zsh", shell, "run_all"),
        ("schema.sql", sql, "CREATE TABLE users"),
    ];
    let written: Vec<(&str, String)> = files.iter().map(|f| (f.0, f.1.clone())).collect();
    for mode in ["deny", "hint"] {
        let sb = project_with(&format!("guard_script_{mode}"), mode, &written);
        for (name, _, symbol) in &files {
            assert!(toc(&sb, name).contains(symbol), "{name}");
            let path = format!("src/api/{name}");
            let cat = format!("cat {path}");
            for harness in ["claude", "agy"] {
                let expected = match (mode, harness) {
                    ("deny", _) => Some("deny"),
                    (_, "claude") => Some("hint"),
                    _ => None,
                };
                for call in [Call::Read(&path), Call::Shell(&cat)] {
                    let got = run(&sb, harness, &call);
                    assert_eq!(
                        got.as_ref().map(|g| g.0),
                        expected,
                        "{mode} {harness} {name} {got:?}"
                    );
                    if let Some((_, text)) = got {
                        assert!(text.contains(&format!("--toc --files {path}")), "{text}");
                    }
                }
            }
        }
    }
}

#[test]
fn guard_is_silent_for_documentation_and_data_files() {
    let files = [
        ("doc.md", filled("# Title\n", "text\n"), "# Title"),
        ("data.toml", filled("[table]\n", "a = 1\n"), "[table]"),
        ("data.yaml", filled("key: 1\n", "# x\n"), "key:"),
        ("data.yml", filled("key: 1\n", "# x\n"), "key:"),
        ("data.json", filled("{\n  \"key\": 1\n}\n", "\n"), "\"key\""),
    ];
    let written: Vec<(&str, String)> = files.iter().map(|f| (f.0, f.1.clone())).collect();
    let sb = project_with("guard_data", "deny", &written);
    for (name, _, heading) in &files {
        assert!(toc(&sb, name).contains(heading), "{name}");
        let path = format!("src/api/{name}");
        let cat = format!("cat {path}");
        for harness in ["claude", "agy"] {
            for call in [Call::Read(&path), Call::Shell(&cat)] {
                assert_eq!(run(&sb, harness, &call), None, "{harness} {name}");
            }
        }
    }
}

#[test]
fn guard_is_silent_for_files_without_an_outline() {
    let files = [
        ("plain.sh", filled("#!/bin/sh\n", "echo x\n")),
        ("plain.sql", filled("SELECT 1;\n", "SELECT 2;\n")),
        ("empty.rs", filled("", "// x\n")),
        ("notes.txt", filled("run() {\n", "text\n")),
    ];
    let sb = project_with("guard_no_outline", "deny", &files);
    // Latin-1: there are functions, but the file cannot be read as text.
    let mut latin = b"run() {\n}\n# \xe9\n".to_vec();
    latin.extend(b"# x\n".repeat(250));
    fs::write(sb.project().join("src/api/plain.sh"), latin).unwrap();
    for name in ["plain.sh", "plain.sql", "empty.rs", "notes.txt"] {
        let path = format!("src/api/{name}");
        for harness in ["claude", "agy"] {
            let call = Call::Read(&path);
            assert_eq!(run(&sb, harness, &call), None, "{harness} {name}");
        }
    }
    // Valid text this time, but no functions: still silent.
    fs::write(
        sb.project().join("src/api/plain.sh"),
        filled("#!/bin/sh\n", "echo x\n"),
    )
    .unwrap();
    assert_eq!(run(&sb, "claude", &Call::Read("src/api/plain.sh")), None);
}

#[test]
fn guard_answers_for_scripts_without_an_extension() {
    let python = filled(
        "#!/usr/bin/env python3\ndef run_all():\n    pass\n",
        "# x\n",
    );
    let shell = filled("#!/bin/bash\nrun_all() {\n  :\n}\n", "# x\n");
    let bare = filled("#!/bin/sh\n", "echo x\n");
    let files = [("tool", python), ("run", shell), ("bare", bare)];
    let sb = project_with("guard_shebang", "deny", &files);
    for name in ["tool", "run"] {
        assert!(toc(&sb, name).contains("run_all"), "{name}");
        let path = format!("src/api/{name}");
        let cat = format!("cat {path}");
        for harness in ["claude", "agy"] {
            for call in [Call::Read(&path), Call::Shell(&cat)] {
                let got = run(&sb, harness, &call);
                let (kind, text) = got.unwrap_or_else(|| panic!("{harness} {name}: silent"));
                assert_eq!(kind, "deny", "{harness} {name}");
                assert!(text.contains(&format!("--toc --files {path}")), "{text}");
            }
        }
    }
    assert_eq!(run(&sb, "claude", &Call::Read("src/api/bare")), None);
}

#[test]
fn guard_is_silent_for_secret_and_binary_files_with_a_shebang() {
    let shell = filled("#!/bin/bash\nrun_all() {\n  :\n}\n", "# x\n");
    let zipapp = filled(
        "#!/usr/bin/env python3\nPK\0\ndef run_all():\n    pass\n",
        "# x\n",
    );
    let files = [
        ("secrets", shell.clone()),
        (".env-prod", shell),
        ("app", zipapp),
    ];
    let sb = project_with("guard_secret", "deny", &files);
    for (name, _) in &files {
        let path = format!("src/api/{name}");
        let cat = format!("cat {path}");
        for harness in ["claude", "agy"] {
            for call in [Call::Read(&path), Call::Shell(&cat)] {
                assert_eq!(run(&sb, harness, &call), None, "{harness} {name}");
            }
        }
    }
}
