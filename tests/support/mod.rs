//! The sandbox shared by the end-to-end test binaries.

// Each test binary uses its own part of this module.
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static SEQ: AtomicU64 = AtomicU64::new(0);

/// Temporary sandbox holding a fake HOME (with XDG dirs) and a project directory.
pub struct Sandbox {
    pub dir: PathBuf,
}

impl Sandbox {
    pub fn new(tag: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("ci_cli_{tag}_{}_{nanos}_{seq}", std::process::id()));
        fs::create_dir_all(dir.join("home")).unwrap();
        fs::create_dir_all(dir.join("project")).unwrap();
        Self { dir }
    }

    pub fn home(&self) -> PathBuf {
        self.dir.join("home")
    }

    pub fn project(&self) -> PathBuf {
        self.dir.join("project")
    }

    pub fn data_home(&self) -> PathBuf {
        self.home().join(".local/share")
    }

    pub fn run(&self, args: &[&str]) -> Output {
        self.run_in(&self.project(), args)
    }

    /// Runs `git` in `cwd` with an isolated config and a fixed identity; panics on failure.
    pub fn git_in(&self, cwd: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(cwd)
            .env("HOME", self.home())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", stderr(&out));
        stdout(&out)
    }

    pub fn run_in(&self, cwd: &Path, args: &[&str]) -> Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_context-init"));
        cmd.args(args)
            .current_dir(cwd)
            .env("HOME", self.home())
            .env("XDG_CONFIG_HOME", self.home().join(".config"))
            .env("XDG_DATA_HOME", self.data_home())
            .env("XDG_CACHE_HOME", self.home().join(".cache"))
            .env("NO_COLOR", "1");
        for (k, _) in std::env::vars() {
            if k.starts_with("CONTEXT_INIT_") {
                cmd.env_remove(k);
            }
        }
        cmd.output().expect("run context-init")
    }

    /// Writes a small Rust project with three modules.
    pub fn write_fixture(&self) {
        let root = self.project();
        self.write_fixture_in(&root);
    }

    pub fn write_fixture_in(&self, root: &Path) {
        fs::create_dir_all(root).unwrap();
        fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(
            root.join("src/main.rs"),
            "mod api;\nmod engine;\nmod store;\nfn main() {}\n",
        )
        .unwrap();
        for m in ["api", "engine", "store"] {
            fs::create_dir_all(root.join("src").join(m)).unwrap();
            fs::write(
                root.join("src").join(m).join("mod.rs"),
                format!("pub struct Thing;\npub fn run_{m}() -> u32 {{\n    1\n}}\n"),
            )
            .unwrap();
        }
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

pub fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

pub fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

impl Sandbox {
    pub fn run_with_stdin(&self, cwd: &Path, args: &[&str], stdin_data: &str) -> Output {
        self.run_with_env(cwd, args, stdin_data, &[])
    }

    pub fn run_with_env(
        &self,
        cwd: &Path,
        args: &[&str],
        stdin_data: &str,
        env: &[(&str, &std::ffi::OsStr)],
    ) -> Output {
        use std::io::Write;
        use std::process::Stdio;
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_context-init"));
        cmd.args(args)
            .current_dir(cwd)
            .env("HOME", self.home())
            .env("XDG_CONFIG_HOME", self.home().join(".config"))
            .env("XDG_DATA_HOME", self.data_home())
            .env("XDG_CACHE_HOME", self.home().join(".cache"))
            .env("NO_COLOR", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (k, _) in std::env::vars() {
            if k.starts_with("CONTEXT_INIT_") {
                cmd.env_remove(k);
            }
        }
        cmd.envs(env.iter().copied());
        let mut child = cmd.spawn().expect("spawn context-init");
        // Some events never read stdin and may exit first: a broken pipe is not a failure.
        let written = child
            .stdin
            .as_mut()
            .expect("piped stdin")
            .write_all(stdin_data.as_bytes());
        if let Err(e) = written {
            assert_eq!(e.kind(), std::io::ErrorKind::BrokenPipe, "write stdin: {e}");
        }
        child.wait_with_output().expect("wait context-init")
    }
}

pub fn central_indexes(data_home: &Path) -> Vec<PathBuf> {
    let projects = data_home.join("context-init/projects");
    fs::read_dir(&projects)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path().join("L0_index.json"))
                .filter(|p| p.is_file())
                .collect()
        })
        .unwrap_or_default()
}
