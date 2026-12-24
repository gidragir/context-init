//! The knowledge base must never show an agent a diff where nothing meaningful changed, and
//! nobody may need to revert or copy its files by hand.
//!
//! Every scenario runs the real binary (no model configured) on a throwaway Git repository in
//! three places at once (the main checkout, a linked worktree, a clone in a directory with
//! another name), applies one change, and asserts the invariants of
//! `docs/superpowers/plans/2026-12-20-content-defined-freshness.md`:
//!
//! 1. `check` reports drift if and only if `update --prune` writes something;
//! 2. a change that renders no differently (a function body, text inside a document, an
//!    untracked file, CRLF line endings) changes no byte and `check` stays OK;
//! 3. a second `update` writes nothing, before and after the commit;
//! 4. all three places end with identical bytes;
//! 5. files Git does not track are in neither the listing nor the verdict.

#![cfg(unix)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static SEQ: AtomicU64 = AtomicU64::new(0);

/// A project fixture: its files (relative to the repository root), the directory the tool
/// runs in and the files the changes touch.
struct Proj {
    name: &'static str,
    /// Directory (relative to the repository root) `context-init` runs in.
    dir: &'static str,
    files: Vec<(&'static str, &'static str)>,
    /// A source file whose function body holds `BODY_V1`.
    body_file: &'static str,
    /// A source file that can take an appended public symbol and the text appended.
    symbol_file: &'static str,
    symbol: &'static str,
    /// A document holding `DOC_V1` past its first paragraph.
    doc_file: &'static str,
    /// Extension and text of a new source file.
    new_src: (&'static str, &'static str),
    /// A tracked source file to delete and another to rename.
    delete_file: &'static str,
    rename_from: &'static str,
    rename_to: &'static str,
}

fn cargo_workspace() -> Proj {
    Proj {
        name: "cargo_ws",
        dir: ".",
        files: vec![
            (
                "Cargo.toml",
                "[package]\nname = \"demo-ws\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\nmembers = [\"crates/*\"]\n",
            ),
            ("src/main.rs", "fn main() {\n    let _s = \"BODY_V1\";\n    println!(\"hi\");\n}\n"),
            (
                "crates/alpha/Cargo.toml",
                "[package]\nname = \"alpha\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
            ),
            (
                "crates/alpha/src/lib.rs",
                "pub mod inner;\n\n/// Runs alpha.\npub fn run() -> u32 {\n    // BODY_V1\n    1\n}\n",
            ),
            (
                "crates/alpha/src/inner/mod.rs",
                "pub fn helper(x: u32) -> u32 {\n    x + 1\n}\n",
            ),
            (
                "crates/beta/Cargo.toml",
                "[package]\nname = \"beta\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
            ),
            (
                "crates/beta/src/lib.rs",
                "pub struct Beta;\n\nimpl Beta {\n    pub fn new() -> Self {\n        Beta\n    }\n}\n",
            ),
            (
                "README.md",
                "# demo-ws\n\nA demo workspace used by the stability tests of the tool.\n\nDOC_V1 sits here.\n",
            ),
            (
                "docs/guide.md",
                "# Guide\n\nHow to use the demo workspace in practice.\n\nDOC_V1 in the guide.\n",
            ),
            ("scripts/old.py", "def old():\n    return 1\n"),
            ("scripts/move_me.py", "def moved():\n    return 2\n"),
        ],
        body_file: "crates/alpha/src/lib.rs",
        symbol_file: "crates/alpha/src/lib.rs",
        symbol: "\npub fn brand_new_symbol() {}\n",
        doc_file: "docs/guide.md",
        new_src: ("rs", "pub fn added() {}\n"),
        delete_file: "scripts/old.py",
        rename_from: "scripts/move_me.py",
        rename_to: "scripts/moved_now.py",
    }
}

fn flat_python() -> Proj {
    Proj {
        name: "flat_python",
        dir: ".",
        files: vec![
            ("requirements.txt", "pytest\n"),
            (
                "main.py",
                "def main():\n    value = \"BODY_V1\"\n    return value\n",
            ),
            ("utils.py", "def util():\n    return 3\n"),
            ("helpers.py", "def helper():\n    return 4\n"),
            ("tests/test_main.py", "def test_main():\n    assert True\n"),
            (
                "README.md",
                "# Flat python\n\nA flat python project for the stability tests.\n\nDOC_V1 sits here.\n",
            ),
            ("old.py", "def old():\n    return 1\n"),
            ("move_me.py", "def moved():\n    return 2\n"),
        ],
        body_file: "main.py",
        symbol_file: "utils.py",
        symbol: "\ndef brand_new_symbol():\n    pass\n",
        doc_file: "README.md",
        new_src: ("py", "def added():\n    pass\n"),
        delete_file: "old.py",
        rename_from: "move_me.py",
        rename_to: "moved_now.py",
    }
}

fn node_project() -> Proj {
    Proj {
        name: "node",
        dir: ".",
        files: vec![
            (
                "package.json",
                "{\n  \"name\": \"demo-node\",\n  \"version\": \"1.0.0\",\n  \"scripts\": {\n    \"build\": \"tsc\",\n    \"test\": \"vitest\",\n    \"lint\": \"eslint .\"\n  }\n}\n",
            ),
            (
                "src/index.ts",
                "export function main(): string {\n  const v = 'BODY_V1';\n  return v;\n}\n",
            ),
            ("src/util.ts", "export function util(): number {\n  return 1;\n}\n"),
            (
                "src/api/routes.ts",
                "export function routes(): string[] {\n  return [];\n}\n",
            ),
            (
                "README.md",
                "# Demo node\n\nA node project for the stability tests of the tool.\n\nDOC_V1 sits here.\n",
            ),
            ("src/old.ts", "export const old = 1;\n"),
            ("src/move_me.ts", "export const moved = 2;\n"),
        ],
        body_file: "src/index.ts",
        symbol_file: "src/util.ts",
        symbol: "\nexport function brandNewSymbol(): void {}\n",
        doc_file: "README.md",
        new_src: ("ts", "export const added = 1;\n"),
        delete_file: "src/old.ts",
        rename_from: "src/move_me.ts",
        rename_to: "src/moved_now.ts",
    }
}

fn docs_with_mise() -> Proj {
    Proj {
        name: "docs_mise",
        dir: ".",
        files: vec![
            (
                "mise.toml",
                "[tasks.build]\nrun = \"echo build\"\n\n[tasks.test]\nrun = \"echo test\"\n",
            ),
            (
                "README.md",
                "# Docs project\n\nDocumentation and a few scripts, no manifest at all.\n\nDOC_V1 sits here.\n",
            ),
            (
                "docs/a.md",
                "# A\n\nThe first document of the set, long enough to count.\n\nDOC_V1 in a.\n",
            ),
            ("docs/b.md", "# B\n\nThe second document of the set.\n"),
            ("docs/c.md", "# C\n\nThe third document of the set.\n"),
            (
                "scripts/deploy.sh",
                "#!/bin/sh\n# BODY_V1\necho deploy\n",
            ),
            ("scripts/old.sh", "#!/bin/sh\necho old\n"),
            ("scripts/move_me.sh", "#!/bin/sh\necho moved\n"),
        ],
        body_file: "scripts/deploy.sh",
        symbol_file: "scripts/deploy.sh",
        symbol: "\nbrand_new_function() {\n  echo new\n}\n",
        doc_file: "docs/a.md",
        new_src: ("sh", "#!/bin/sh\necho added\n"),
        delete_file: "scripts/old.sh",
        rename_from: "scripts/move_me.sh",
        rename_to: "scripts/moved_now.sh",
    }
}

/// A web app nested two levels deep in a repository that also holds other things.
fn nested_in_monorepo() -> Proj {
    Proj {
        name: "monorepo",
        dir: "apps/web",
        files: vec![
            ("README.md", "# Monorepo\n\nThe repository around the app.\n"),
            ("tools/tool.sh", "#!/bin/sh\necho tool\n"),
            (
                "apps/web/package.json",
                "{\n  \"name\": \"web\",\n  \"version\": \"1.0.0\",\n  \"scripts\": {\n    \"build\": \"vite build\",\n    \"test\": \"vitest\"\n  }\n}\n",
            ),
            (
                "apps/web/src/index.ts",
                "export function main(): string {\n  const v = 'BODY_V1';\n  return v;\n}\n",
            ),
            ("apps/web/src/util.ts", "export function util(): number {\n  return 1;\n}\n"),
            (
                "apps/web/README.md",
                "# Web\n\nThe web app of the monorepo, used by the stability tests.\n\nDOC_V1 sits here.\n",
            ),
            ("apps/web/src/old.ts", "export const old = 1;\n"),
            ("apps/web/src/move_me.ts", "export const moved = 2;\n"),
        ],
        body_file: "apps/web/src/index.ts",
        symbol_file: "apps/web/src/util.ts",
        symbol: "\nexport function brandNewSymbol(): void {}\n",
        doc_file: "apps/web/README.md",
        new_src: ("ts", "export const added = 1;\n"),
        delete_file: "apps/web/src/old.ts",
        rename_from: "apps/web/src/move_me.ts",
        rename_to: "apps/web/src/moved_now.ts",
    }
}

/// A crate whose root `src/` holds files next to subdirectories.
fn root_src_with_subdirs() -> Proj {
    Proj {
        name: "root_src",
        dir: ".",
        files: vec![
            (
                "Cargo.toml",
                "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
            ),
            (
                "src/main.rs",
                "mod api;\n\nfn main() {\n    let _s = \"BODY_V1\";\n}\n",
            ),
            ("src/api/mod.rs", "pub mod users;\n"),
            ("src/api/users.rs", "pub fn users() -> u32 {\n    1\n}\n"),
            (
                "README.md",
                "# demo\n\nA crate with files directly in src.\n\nDOC_V1 sits here.\n",
            ),
            ("src/old.rs", "pub fn old() {}\n"),
            ("src/move_me.rs", "pub fn moved() {}\n"),
        ],
        body_file: "src/main.rs",
        symbol_file: "src/main.rs",
        symbol: "\npub fn brand_new_symbol() {}\n",
        doc_file: "README.md",
        new_src: ("rs", "pub fn added() {}\n"),
        delete_file: "src/old.rs",
        rename_from: "src/move_me.rs",
        rename_to: "src/moved_now.rs",
    }
}

/// One change applied identically in every place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    None,
    BodyEdit,
    DocTextEdit,
    NewPublicSymbol,
    NewFileStaged,
    UntrackedSource,
    UntrackedDocument,
    /// A new directory of code nobody added: it must not become a module nor change the
    /// layout of its parent.
    UntrackedDirectory,
    /// A manifest nobody added: it must not change the commands.
    UntrackedManifest,
    Deletion,
    DeletionStaged,
    Rename,
    NewMiseTask,
    RevertedCommands,
    Crlf,
    ScriptWithCarriageReturn,
}

impl Change {
    const ALL: [Change; 16] = [
        Change::None,
        Change::BodyEdit,
        Change::DocTextEdit,
        Change::NewPublicSymbol,
        Change::NewFileStaged,
        Change::UntrackedSource,
        Change::UntrackedDocument,
        Change::UntrackedDirectory,
        Change::UntrackedManifest,
        Change::Deletion,
        Change::DeletionStaged,
        Change::Rename,
        Change::NewMiseTask,
        Change::RevertedCommands,
        Change::Crlf,
        Change::ScriptWithCarriageReturn,
    ];

    /// Changes after which the knowledge base must not differ by a single byte.
    fn is_quiet(self) -> bool {
        matches!(
            self,
            Change::None
                | Change::BodyEdit
                | Change::DocTextEdit
                | Change::UntrackedSource
                | Change::UntrackedDocument
                | Change::UntrackedDirectory
                | Change::UntrackedManifest
                | Change::Crlf
        )
    }
}

struct Sandbox {
    root: PathBuf,
}

impl Sandbox {
    fn new(tag: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("ci_kbs_{tag}_{}_{nanos}_{seq}", std::process::id()));
        fs::create_dir_all(root.join("home")).unwrap();
        fs::create_dir_all(root.join("fakebin")).unwrap();
        Self { root }
    }

    fn path_var(&self, with_rtk: bool) -> String {
        let git_dir = ["/usr/bin", "/bin", "/usr/local/bin"]
            .iter()
            .find(|d| Path::new(d).join("git").is_file())
            .copied()
            .unwrap_or("/usr/bin");
        if with_rtk {
            format!("{}:{git_dir}:/bin", self.root.join("fakebin").display())
        } else {
            format!("{git_dir}:/bin")
        }
    }

    fn install_fake_rtk(&self) {
        let rtk = self.root.join("fakebin/rtk");
        fs::write(&rtk, "#!/bin/sh\nexec \"$@\"\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&rtk, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn tool(&self, cwd: &Path, args: &[&str], with_rtk: bool) -> Output {
        // `KB_STABILITY_BIN` points the matrix at another binary (to compare with a release).
        let bin = std::env::var("KB_STABILITY_BIN")
            .unwrap_or_else(|_| env!("CARGO_BIN_EXE_context-init").to_string());
        let mut cmd = Command::new(bin);
        cmd.args(args)
            .current_dir(cwd)
            .env_clear()
            .env("PATH", self.path_var(with_rtk))
            .env("HOME", self.root.join("home"))
            .env("XDG_CONFIG_HOME", self.root.join("home/.config"))
            .env("XDG_DATA_HOME", self.root.join("home/.local/share"))
            .env("XDG_CACHE_HOME", self.root.join("home/.cache"))
            .env("NO_COLOR", "1");
        cmd.output().expect("run context-init")
    }

    fn git_output(&self, cwd: &Path, args: &[&str]) -> Output {
        Command::new("git")
            .args(args)
            .current_dir(cwd)
            .env("PATH", self.path_var(false))
            .env("HOME", self.root.join("home"))
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env("GIT_EDITOR", "true")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap()
    }

    fn git(&self, cwd: &Path, args: &[&str]) -> String {
        let out = self.git_output(cwd, args);
        assert!(
            out.status.success(),
            "git {args:?} in {}: {}",
            cwd.display(),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn text(out: &Output) -> String {
    format!(
        "status={:?}\nstdout:\n{}\nstderr:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// Bytes of everything the tool owns in a project: the knowledge base and `AGENTS.md`
/// (repository-wide, found upwards from `dir` when the project is nested).
fn snapshot(project: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    fn walk(dir: &Path, base: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        let Ok(read) = fs::read_dir(dir) else {
            return;
        };
        for entry in read.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, base, out);
            } else if let Ok(bytes) = fs::read(&path) {
                out.insert(
                    path.strip_prefix(base)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                    bytes,
                );
            }
        }
    }
    walk(&project.join(".context-init"), project, &mut out);
    if let Ok(bytes) = fs::read(project.join("AGENTS.md")) {
        out.insert("AGENTS.md".to_string(), bytes);
    }
    out
}

fn diff_of(a: &BTreeMap<String, Vec<u8>>, b: &BTreeMap<String, Vec<u8>>) -> Vec<String> {
    let mut keys: Vec<&String> = a.keys().chain(b.keys()).collect();
    keys.sort();
    keys.dedup();
    keys.into_iter()
        .filter(|k| a.get(*k) != b.get(*k))
        .cloned()
        .collect()
}

/// A place the tool runs in: a repository root and the project directory inside it.
struct Place {
    label: &'static str,
    repo: PathBuf,
    project: PathBuf,
}

fn write_file(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

/// Builds the main checkout (initialised, KB committed) and its two siblings.
fn build_places(sb: &Sandbox, proj: &Proj, with_rtk: bool) -> Vec<Place> {
    let main = sb.root.join("main-checkout");
    fs::create_dir_all(&main).unwrap();
    sb.git(&main, &["init", "-q", "-b", "main"]);
    for (rel, content) in &proj.files {
        write_file(&main, rel, content);
    }
    write_file(
        &main,
        &format!("{}/.context-init.toml", proj.dir),
        "touch_agents_md = true\n",
    );
    sb.git(&main, &["add", "-A"]);
    sb.git(&main, &["commit", "-q", "-m", "source"]);
    let project = main.join(proj.dir);
    let init = sb.tool(&project, &["init", "--compact"], with_rtk);
    assert!(init.status.success(), "init: {}", text(&init));
    sb.git(&main, &["add", "-A"]);
    sb.git(&main, &["commit", "-q", "-m", "knowledge"]);

    let worktree = sb.root.join("linked-worktree");
    sb.git(
        &main,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "wt",
            worktree.to_str().unwrap(),
        ],
    );
    let clone = sb.root.join("a-differently-named-clone");
    sb.git(
        &sb.root,
        &[
            "clone",
            "-q",
            main.to_str().unwrap(),
            clone.to_str().unwrap(),
        ],
    );
    [("main", main), ("worktree", worktree), ("clone", clone)]
        .into_iter()
        .map(|(label, repo)| Place {
            label,
            project: repo.join(proj.dir),
            repo,
        })
        .collect()
}

fn append(root: &Path, rel: &str, extra: &str) {
    let path = root.join(rel);
    let mut text = fs::read_to_string(&path).unwrap();
    text.push_str(extra);
    fs::write(path, text).unwrap();
}

fn replace_in(root: &Path, rel: &str, from: &str, to: &str) {
    let path = root.join(rel);
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains(from), "{rel} lacks {from}");
    fs::write(path, text.replacen(from, to, 1)).unwrap();
}

fn to_crlf(dir: &Path) {
    let Ok(read) = fs::read_dir(dir) else {
        return;
    };
    for entry in read.flatten() {
        let path = entry.path();
        if path.file_name().is_some_and(|n| n == ".git") {
            continue;
        }
        if path.is_dir() {
            to_crlf(&path);
        } else if let Ok(text) = fs::read_to_string(&path) {
            fs::write(&path, text.replace("\r\n", "\n").replace('\n', "\r\n")).unwrap();
        }
    }
}

fn apply(sb: &Sandbox, place: &Place, proj: &Proj, change: Change) {
    let repo = &place.repo;
    let ext = proj.new_src.0;
    let new_src_rel = format!(
        "{}/added_module.{ext}",
        Path::new(proj.symbol_file)
            .parent()
            .unwrap()
            .to_string_lossy()
    );
    let new_src_rel = new_src_rel.trim_start_matches('/').to_string();
    match change {
        Change::None => {}
        Change::BodyEdit => replace_in(repo, proj.body_file, "BODY_V1", "BODY_V2 and more"),
        Change::DocTextEdit => replace_in(repo, proj.doc_file, "DOC_V1", "DOC_V2 reworded text"),
        Change::NewPublicSymbol => append(repo, proj.symbol_file, proj.symbol),
        Change::NewFileStaged => {
            write_file(repo, &new_src_rel, proj.new_src.1);
            sb.git(repo, &["add", &new_src_rel]);
        }
        Change::UntrackedSource => write_file(repo, &new_src_rel, proj.new_src.1),
        Change::UntrackedDocument => {
            let dir = Path::new(proj.doc_file).parent().unwrap().to_string_lossy();
            let rel = format!("{dir}/draft_notes.md");
            write_file(
                repo,
                rel.trim_start_matches('/'),
                "# Draft\n\nAn unfinished draft of notes.\n",
            );
        }
        Change::UntrackedDirectory => {
            let dir = Path::new(proj.symbol_file)
                .parent()
                .unwrap()
                .to_string_lossy();
            let rel = format!("{dir}/untracked_dir/inner.{ext}");
            write_file(repo, rel.trim_start_matches('/'), proj.new_src.1);
            write_file(
                repo,
                &format!("untracked_top_{}/code.{ext}", proj.name),
                proj.new_src.1,
            );
        }
        Change::UntrackedManifest => {
            let rel = format!("{}/mise.local.toml", proj.dir);
            write_file(repo, &rel, "[tasks.build]\nrun = \"echo local\"\n");
            let rel = format!("{}/Makefile", proj.dir);
            write_file(repo, &rel, "build:\n\techo local\n");
            if proj.dir == "." && !proj.files.iter().any(|(f, _)| *f == "mise.toml") {
                write_file(repo, "mise.toml", "[tasks.test]\nrun = \"echo local\"\n");
            }
        }
        Change::Deletion => fs::remove_file(repo.join(proj.delete_file)).unwrap(),
        Change::DeletionStaged => {
            sb.git(repo, &["rm", "-q", proj.delete_file]);
        }
        Change::Rename => {
            sb.git(repo, &["mv", proj.rename_from, proj.rename_to]);
        }
        Change::NewMiseTask => {
            let rel = format!("{}/mise.toml", proj.dir);
            let path = repo.join(&rel);
            if path.is_file() {
                append(repo, &rel, "\n[tasks.release]\nrun = \"echo release\"\n");
            } else {
                write_file(repo, &rel, "[tasks.build]\nrun = \"echo build\"\n\n[tasks.release]\nrun = \"echo release\"\n");
            }
            sb.git(repo, &["add", &rel]);
        }
        Change::RevertedCommands => {
            let commands = place
                .project
                .join(".context-init/knowledge/cli/commands.md");
            if commands.is_file() {
                fs::write(&commands, "# old commands\n\nreverted by hand\n").unwrap();
            }
        }
        Change::Crlf => to_crlf(repo),
        Change::ScriptWithCarriageReturn => {
            let dir = Path::new(proj.symbol_file)
                .parent()
                .unwrap()
                .to_string_lossy();
            let rel = format!("{dir}/with_cr.py");
            write_file(
                repo,
                rel.trim_start_matches('/'),
                "def first(a,\rb):\r\n    return a\r\n\r\ndef second():\r    pass\r\n",
            );
            sb.git(repo, &["add", rel.trim_start_matches('/')]);
        }
    }
}

fn check_ok(sb: &Sandbox, place: &Place, with_rtk: bool) -> (bool, String) {
    let out = sb.tool(
        &place.project,
        &["check", "--exit-code", "--compact"],
        with_rtk,
    );
    (out.status.success(), text(&out))
}

/// Runs one change in the three places and asserts the invariants.
fn scenario(proj: &Proj, change: Change) {
    let sb = Sandbox::new(&format!("{}_{change:?}", proj.name));
    let places = build_places(&sb, proj, false);
    let ctx = format!("[{} / {change:?}]", proj.name);

    // Before anything changes the base is quiet everywhere.
    for place in &places {
        let (ok, out) = check_ok(&sb, place, false);
        assert!(ok, "{ctx} {} check right after init: {out}", place.label);
    }
    let initial: Vec<_> = places.iter().map(|p| snapshot(&p.project)).collect();

    for place in &places {
        apply(&sb, place, proj, change);
    }

    let mut results: Vec<BTreeMap<String, Vec<u8>>> = Vec::new();
    for (place, before) in places.iter().zip(&initial) {
        let label = place.label;
        let reverted_before = snapshot(&place.project);
        let (check_before_ok, check_before) = check_ok(&sb, place, false);

        // Invariant 1: drift if and only if update writes.
        let upd = sb.tool(&place.project, &["update", "--prune", "--compact"], false);
        assert!(upd.status.success(), "{ctx} {label} update: {}", text(&upd));
        let after = snapshot(&place.project);
        let wrote = !diff_of(&reverted_before, &after).is_empty();
        assert_eq!(
            !check_before_ok, wrote,
            "{ctx} {label}: check said ok={check_before_ok} but update wrote={wrote} ({:?})\n{check_before}\n{}",
            diff_of(&reverted_before, &after),
            text(&upd)
        );

        // Invariant 2: quiet changes leave the knowledge base untouched.
        if change.is_quiet() {
            assert!(
                diff_of(&reverted_before, &after).is_empty(),
                "{ctx} {label}: a quiet change rewrote {:?}",
                diff_of(&reverted_before, &after)
            );
            let _ = before;
            assert!(
                check_before_ok,
                "{ctx} {label}: quiet change drifted: {check_before}"
            );
        }
        if change == Change::RevertedCommands {
            assert!(
                !check_before_ok,
                "{ctx} {label}: reverted commands.md not reported"
            );
            assert!(
                diff_of(before, &after).is_empty(),
                "{ctx} {label}: reverted commands.md not restored: {:?}",
                diff_of(before, &after)
            );
        }

        // Verdict after update.
        let (ok, out) = check_ok(&sb, place, false);
        assert!(ok, "{ctx} {label}: check after update: {out}");

        // Invariant 3: idempotent, before and after the commit.
        let again = sb.tool(&place.project, &["update", "--prune", "--compact"], false);
        assert!(again.status.success(), "{ctx} {label}: {}", text(&again));
        assert!(
            diff_of(&after, &snapshot(&place.project)).is_empty(),
            "{ctx} {label}: second update wrote {:?}",
            diff_of(&after, &snapshot(&place.project))
        );
        if !matches!(
            change,
            Change::UntrackedSource
                | Change::UntrackedDocument
                | Change::UntrackedDirectory
                | Change::UntrackedManifest
        ) {
            sb.git(&place.repo, &["add", "-A"]);
        }
        sb.git(
            &place.repo,
            &["commit", "-q", "--allow-empty", "-m", "change"],
        );
        let third = sb.tool(&place.project, &["update", "--prune", "--compact"], false);
        assert!(third.status.success(), "{ctx} {label}: {}", text(&third));
        assert!(
            diff_of(&after, &snapshot(&place.project)).is_empty(),
            "{ctx} {label}: update after the commit wrote {:?}",
            diff_of(&after, &snapshot(&place.project))
        );
        let (ok, out) = check_ok(&sb, place, false);
        assert!(ok, "{ctx} {label}: check after commit: {out}");

        // Invariant 5: an untracked file is explained, not listed.
        if matches!(change, Change::UntrackedSource | Change::UntrackedDocument) {
            let err = String::from_utf8_lossy(&third.stderr).into_owned();
            assert!(
                err.contains("git add")
                    && (err.contains("added_module") || err.contains("draft_notes")),
                "{ctx} {label}: the skipped file is not explained: {err}"
            );
            let listed = after
                .iter()
                .filter(|(k, _)| k.ends_with(".md") || k.ends_with(".json"))
                .any(|(_, v)| {
                    let t = String::from_utf8_lossy(v);
                    t.contains("added_module") || t.contains("draft_notes")
                });
            assert!(!listed, "{ctx} {label}: an untracked file was listed");
        }
        results.push(snapshot(&place.project));
    }

    // Invariant 4: the same bytes in every place.
    for (place, snap) in places.iter().zip(&results).skip(1) {
        // The commit added by the scenario differs only in HEAD, which the cards do not record
        // when they are not rewritten; compare what the tool owns.
        assert!(
            diff_of(&results[0], snap).is_empty(),
            "{ctx}: {} differs from main in {:?}",
            place.label,
            diff_of(&results[0], snap)
        );
    }
}

fn run_matrix(proj: Proj) {
    let mut failures = Vec::new();
    for change in Change::ALL {
        let outcome = std::panic::catch_unwind(|| scenario(&proj, change));
        if let Err(e) = outcome {
            let msg = e
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();
            failures.push(msg);
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[test]
fn cargo_workspace_is_stable() {
    run_matrix(cargo_workspace());
}

#[test]
fn flat_python_is_stable() {
    run_matrix(flat_python());
}

#[test]
fn node_project_is_stable() {
    run_matrix(node_project());
}

#[test]
fn docs_with_mise_is_stable() {
    run_matrix(docs_with_mise());
}

#[test]
fn project_nested_in_a_monorepo_is_stable() {
    run_matrix(nested_in_monorepo());
}

#[test]
fn root_src_with_subdirs_is_stable() {
    run_matrix(root_src_with_subdirs());
}

/// `rtk` on the machine decides the form of the commands only for a base that has none yet:
/// a base written without it stays without it where it is installed, and the reverse.
#[test]
fn rtk_on_the_machine_does_not_change_the_bytes() {
    for built_with_rtk in [false, true] {
        let proj = cargo_workspace();
        let sb = Sandbox::new(&format!("rtk_{built_with_rtk}"));
        sb.install_fake_rtk();
        let places = build_places(&sb, &proj, built_with_rtk);
        let main = &places[0];
        let initial = snapshot(&main.project);
        for with_rtk in [false, true] {
            let out = sb.tool(&main.project, &["update", "--prune", "--compact"], with_rtk);
            assert!(out.status.success(), "{}", text(&out));
            assert!(
                diff_of(&initial, &snapshot(&main.project)).is_empty(),
                "rtk={with_rtk} (built with rtk={built_with_rtk}) rewrote {:?}",
                diff_of(&initial, &snapshot(&main.project))
            );
            let (ok, out) = check_ok(&sb, main, with_rtk);
            assert!(ok, "rtk={with_rtk} (built with {built_with_rtk}): {out}");
        }
        // A new task keeps the form the base already uses.
        write_file(
            &main.repo,
            "mise.toml",
            "[tasks.build]\nrun = \"echo build\"\n\n[tasks.release]\nrun = \"echo release\"\n",
        );
        sb.git(&main.repo, &["add", "mise.toml"]);
        let with = sb.tool(
            &main.project,
            &["update", "--prune", "--compact"],
            !built_with_rtk,
        );
        assert!(with.status.success(), "{}", text(&with));
        let index =
            fs::read_to_string(main.project.join(".context-init/knowledge/L0_index.json")).unwrap();
        assert_eq!(
            index.contains("\"rtk "),
            built_with_rtk,
            "the form of the commands followed the machine, not the base:\n{index}"
        );
    }
}

/// A base built with `--deep` stays what it is under a plain `update`.
#[test]
fn deep_base_is_stable_under_plain_update() {
    let proj = cargo_workspace();
    let sb = Sandbox::new("deep");
    let places = build_places(&sb, &proj, false);
    let main = &places[0];
    let deep = sb.tool(
        &main.project,
        &["init", "--force", "--deep", "--compact"],
        false,
    );
    assert!(deep.status.success(), "{}", text(&deep));
    let deep_snapshot = snapshot(&main.project);
    let plain = sb.tool(&main.project, &["update", "--prune", "--compact"], false);
    assert!(plain.status.success(), "{}", text(&plain));
    assert!(
        diff_of(&deep_snapshot, &snapshot(&main.project)).is_empty(),
        "plain update rewrote a deep base: {:?}",
        diff_of(&deep_snapshot, &snapshot(&main.project))
    );
    let (ok, out) = check_ok(&sb, main, false);
    assert!(ok, "{out}");
}

// --- recovery from merge conflicts ---

const INDEX: &str = ".context-init/knowledge/L0_index.json";
const ALPHA_CARD: &str = ".context-init/knowledge/subsystems/crates_alpha.md";

/// Runs a Git command that is expected to stop on a conflict.
fn git_conflicts(sb: &Sandbox, cwd: &Path, args: &[&str]) {
    let out = sb.git_output(cwd, args);
    assert!(!out.status.success(), "git {args:?} did not conflict");
}

fn marked_files(project: &Path) -> Vec<String> {
    snapshot(project)
        .into_iter()
        .filter(|(_, bytes)| {
            String::from_utf8_lossy(bytes)
                .lines()
                .any(|l| l.starts_with("<<<<<<< ") || l.starts_with(">>>>>>> "))
        })
        .map(|(name, _)| name)
        .collect()
}

fn update_ok(sb: &Sandbox, place: &Place) -> String {
    let out = sb.tool(&place.project, &["update", "--prune", "--compact"], false);
    assert!(out.status.success(), "{}", text(&out));
    text(&out)
}

/// Commits `change` together with the refreshed knowledge base on a new branch off `main`.
fn branch(sb: &Sandbox, place: &Place, name: &str, change: impl Fn(&Path)) {
    sb.git(&place.repo, &["switch", "-q", "-c", name, "main"]);
    change(&place.repo);
    sb.git(&place.repo, &["add", "-A"]);
    update_ok(sb, place);
    sb.git(&place.repo, &["add", "-A"]);
    sb.git(&place.repo, &["commit", "-q", "-m", name]);
}

fn index_of(project: &Path) -> serde_json::Value {
    serde_json::from_slice(&fs::read(project.join(INDEX)).unwrap()).unwrap()
}

fn subsystem<'a>(index: &'a serde_json::Value, id: &str) -> Option<&'a serde_json::Value> {
    index["subsystems"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == id)
}

/// Describes subsystem `id` as `source` would, in the index only (like a hand edit).
fn describe(project: &Path, id: &str, summary: &str, source: &str) {
    let mut index = index_of(project);
    let sub = index["subsystems"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|s| s["id"] == id)
        .unwrap();
    sub["summary"] = summary.into();
    sub["summary_source"] = source.into();
    let text = format!("{}\n", serde_json::to_string_pretty(&index).unwrap());
    fs::write(project.join(INDEX), text).unwrap();
}

/// After the recovery nothing is left to do: no markers, no drift, a quiet second run, and
/// the same after the commit.
fn assert_recovered(sb: &Sandbox, place: &Place) {
    assert_eq!(marked_files(&place.project), Vec::<String>::new());
    let (ok, out) = check_ok(sb, place, false);
    assert!(ok, "{out}");
    let recovered = snapshot(&place.project);
    sb.git(&place.repo, &["add", "-A"]);
    update_ok(sb, place);
    assert_eq!(
        diff_of(&recovered, &snapshot(&place.project)),
        Vec::<String>::new()
    );
}

fn two_branches_in_one_subsystem(tag: &str) -> (Sandbox, Vec<Place>) {
    let sb = Sandbox::new(tag);
    let places = build_places(&sb, &cargo_workspace(), false);
    branch(&sb, &places[0], "one", |r| {
        write_file(r, "crates/alpha/src/one.rs", "pub fn one() {}\n")
    });
    branch(&sb, &places[0], "two", |r| {
        write_file(r, "crates/alpha/src/two.rs", "pub fn two() {}\n")
    });
    (sb, places)
}

#[test]
fn update_recovers_the_base_from_a_merge_conflict() {
    let (sb, places) = two_branches_in_one_subsystem("merge");
    let main = &places[0];
    git_conflicts(&sb, &main.repo, &["merge", "--no-edit", "one"]);
    assert!(marked_files(&main.project).contains(&INDEX.to_string()));

    for args in [
        vec!["check", "--compact"],
        vec!["pack", "crates_alpha", "--toc"],
        vec!["search", "alpha"],
    ] {
        let out = sb.tool(&main.project, &args, false);
        assert!(!out.status.success(), "{args:?}: {}", text(&out));
        let out = text(&out);
        assert!(out.contains("merge conflict"), "{args:?}: {out}");
        assert!(
            out.contains("context-init update --prune"),
            "{args:?}: {out}"
        );
    }

    let out = update_ok(&sb, main);
    assert!(out.contains("merge conflict"), "{out}");
    assert_recovered(&sb, main);
    let index = fs::read_to_string(main.project.join(INDEX)).unwrap();
    assert!(index.contains("alpha/src/one.rs") && index.contains("alpha/src/two.rs"));
    sb.git(&main.repo, &["commit", "-q", "-m", "merge"]);
    let (ok, out) = check_ok(&sb, main, false);
    assert!(ok, "{out}");
}

#[test]
fn update_recovers_the_base_during_a_rebase_in_a_worktree() {
    let (sb, places) = two_branches_in_one_subsystem("rebase");
    let wt = &places[1];
    sb.git(&places[0].repo, &["switch", "-q", "main"]);
    sb.git(&wt.repo, &["switch", "-q", "two"]);
    git_conflicts(&sb, &wt.repo, &["rebase", "one"]);
    update_ok(&sb, wt);
    assert_recovered(&sb, wt);
    sb.git(&wt.repo, &["rebase", "--continue"]);
    let (ok, out) = check_ok(&sb, wt, false);
    assert!(ok, "{out}");
}

#[test]
fn recovery_handles_a_subsystem_deleted_in_one_branch() {
    let sb = Sandbox::new("merge_delete");
    let places = build_places(&sb, &cargo_workspace(), false);
    let main = &places[0];
    branch(&sb, main, "gone", |r| {
        fs::remove_dir_all(r.join("crates/beta")).unwrap();
        write_file(r, "crates/alpha/src/one.rs", "pub fn one() {}\n");
    });
    branch(&sb, main, "kept", |r| {
        write_file(r, "crates/alpha/src/two.rs", "pub fn two() {}\n")
    });
    git_conflicts(&sb, &main.repo, &["merge", "--no-edit", "gone"]);
    update_ok(&sb, main);
    assert_recovered(&sb, main);
    assert!(subsystem(&index_of(&main.project), "crates_beta").is_none());
    assert!(!main
        .project
        .join(".context-init/knowledge/subsystems/crates_beta.md")
        .exists());
}

#[test]
fn recovery_keeps_the_descriptions_of_both_branches() {
    let sb = Sandbox::new("merge_summaries");
    let places = build_places(&sb, &cargo_workspace(), false);
    let main = &places[0];
    // `one` describes beta by hand and alpha by a model, `two` describes alpha by hand.
    branch(&sb, main, "one", |r| {
        write_file(r, "crates/alpha/src/one.rs", "pub fn one() {}\n");
        describe(r, "crates_beta", "Beta by hand.", "manual");
        describe(r, "crates_alpha", "Alpha by a model.", "llm");
    });
    branch(&sb, main, "two", |r| {
        write_file(r, "crates/alpha/src/two.rs", "pub fn two() {}\n");
        describe(r, "crates_alpha", "Alpha by hand.", "manual");
    });
    for (from, into) in [("one", "two"), ("two", "one")] {
        sb.git(&main.repo, &["switch", "-q", into]);
        git_conflicts(&sb, &main.repo, &["merge", "--no-edit", from]);
        update_ok(&sb, main);
        assert_recovered(&sb, main);
        let index = index_of(&main.project);
        for (id, summary) in [
            ("crates_beta", "Beta by hand."),
            ("crates_alpha", "Alpha by hand."),
        ] {
            let sub = subsystem(&index, id).unwrap();
            assert_eq!(sub["summary"], summary, "{from} into {into}");
            assert_eq!(sub["summary_source"], "manual", "{from} into {into}");
        }
        sb.git(&main.repo, &["merge", "--abort"]);
    }
}

#[test]
fn recovery_keeps_hand_edited_cards() {
    let sb = Sandbox::new("merge_cards");
    let places = build_places(&sb, &cargo_workspace(), false);
    let main = &places[0];
    let edit = |r: &Path, note: &str| append(r, ALPHA_CARD, note);
    branch(&sb, main, "generated", |r| {
        write_file(r, "crates/alpha/src/one.rs", "pub fn one() {}\n")
    });
    branch(&sb, main, "edited", |r| {
        write_file(r, "crates/alpha/src/two.rs", "pub fn two() {}\n");
        replace_in(
            r,
            ALPHA_CARD,
            "| `crates/alpha/src/lib.rs`",
            "| see lib.rs `crates/alpha/src/lib.rs`",
        );
        edit(r, "\nNote of the first author.\n");
    });
    branch(&sb, main, "edited2", |r| {
        write_file(r, "crates/alpha/src/three.rs", "pub fn three() {}\n");
        edit(r, "\nNote of the second author.\n");
    });

    // One side edited the card: its text wins from either direction.
    sb.git(&main.repo, &["switch", "-q", "generated"]);
    git_conflicts(&sb, &main.repo, &["merge", "--no-edit", "edited"]);
    update_ok(&sb, main);
    assert_recovered(&sb, main);
    let card = fs::read_to_string(main.project.join(ALPHA_CARD)).unwrap();
    assert!(card.contains("Note of the first author."), "{card}");
    sb.git(&main.repo, &["reset", "-q", "--hard"]);

    // Both sides did: the text is left to a person, and `check` keeps saying so.
    sb.git(&main.repo, &["switch", "-q", "edited"]);
    git_conflicts(&sb, &main.repo, &["merge", "--no-edit", "edited2"]);
    let out = update_ok(&sb, main);
    assert!(out.contains("crates_alpha.md"), "{out}");
    assert_eq!(marked_files(&main.project), vec![ALPHA_CARD.to_string()]);
    let (ok, out) = check_ok(&sb, main, false);
    assert!(
        !ok && out.contains("crates_alpha: unresolved merge conflict"),
        "{out}"
    );
}

#[test]
fn recovery_waits_for_the_sources_and_leaves_a_damaged_index_alone() {
    let sb = Sandbox::new("merge_refuse");
    let places = build_places(&sb, &cargo_workspace(), false);
    let main = &places[0];
    for name in ["one", "two"] {
        branch(&sb, main, name, |r| {
            write_file(r, &format!("crates/alpha/src/{name}.rs"), "pub fn x() {}\n");
            replace_in(r, "crates/alpha/src/lib.rs", "BODY_V1", name);
        });
    }
    git_conflicts(&sb, &main.repo, &["merge", "--no-edit", "one"]);
    let before = snapshot(&main.project);
    let out = sb.tool(&main.project, &["update", "--prune", "--compact"], false);
    assert!(!out.status.success(), "{}", text(&out));
    assert!(
        text(&out).contains("crates/alpha/src/lib.rs"),
        "{}",
        text(&out)
    );
    assert!(diff_of(&before, &snapshot(&main.project)).is_empty());
    // Resolved in the file is enough; `git add` may come later.
    write_file(
        &main.repo,
        "crates/alpha/src/lib.rs",
        "pub mod inner;\npub fn run() {}\n",
    );
    update_ok(&sb, main);
    assert_recovered(&sb, main);

    sb.git(&main.repo, &["reset", "-q", "--hard"]);
    fs::write(main.project.join(INDEX), "{ \"schema_version\": 4, oops\n").unwrap();
    let before = snapshot(&main.project);
    let out = sb.tool(&main.project, &["update", "--prune", "--compact"], false);
    assert!(!out.status.success(), "{}", text(&out));
    assert!(diff_of(&before, &snapshot(&main.project)).is_empty());
}

/// Leaves the main checkout on `two` after a finished conflicting rebase onto `one` with a
/// stale `REBASE_HEAD`, and adds `three` with a description written by hand. Older Git keeps
/// that file, newer Git (seen in 2.98) removes it, so it is put back here.
fn after_a_finished_rebase(tag: &str) -> (Sandbox, Vec<Place>) {
    let (sb, places) = two_branches_in_one_subsystem(tag);
    let main = &places[0];
    branch(&sb, main, "three", |r| {
        write_file(r, "crates/alpha/src/three.rs", "pub fn three() {}\n");
        describe(r, "crates_beta", "Beta by hand.", "manual");
    });
    sb.git(&main.repo, &["switch", "-q", "two"]);
    git_conflicts(&sb, &main.repo, &["rebase", "one"]);
    let rebase_head = main.repo.join(".git/REBASE_HEAD");
    let stale = fs::read(&rebase_head).unwrap();
    update_ok(&sb, main);
    sb.git(&main.repo, &["add", "-A"]);
    sb.git(&main.repo, &["rebase", "--continue"]);
    fs::write(&rebase_head, stale).unwrap();
    (sb, places)
}

/// Runs a conflicting `args`, adds the markers as they are and recovers.
fn recover_after_add(sb: &Sandbox, place: &Place, args: &[&str]) {
    git_conflicts(sb, &place.repo, args);
    assert!(marked_files(&place.project).contains(&INDEX.to_string()));
    sb.git(&place.repo, &["add", "-A"]);
    update_ok(sb, place);
    let index = index_of(&place.project);
    let beta = subsystem(&index, "crates_beta").unwrap();
    assert_eq!(beta["summary"], "Beta by hand.");
    assert_recovered(sb, place);
}

#[test]
fn a_leftover_rebase_head_does_not_replace_a_squashed_branch() {
    let (sb, places) = after_a_finished_rebase("stale_squash");
    recover_after_add(&sb, &places[0], &["merge", "--squash", "three"]);
}

#[test]
fn a_leftover_rebase_head_does_not_replace_a_picked_commit() {
    let (sb, places) = after_a_finished_rebase("stale_pick");
    recover_after_add(&sb, &places[0], &["cherry-pick", "three"]);
}

#[test]
fn recovery_keeps_a_healthy_index_on_disk() {
    let (sb, places) = two_branches_in_one_subsystem("healthy_index");
    let main = &places[0];
    git_conflicts(&sb, &main.repo, &["merge", "--no-edit", "one"]);
    assert!(marked_files(&main.project).contains(&ALPHA_CARD.to_string()));
    let ours = sb.git(&main.repo, &["show", &format!("HEAD:{INDEX}")]);
    fs::write(main.project.join(INDEX), ours).unwrap();
    describe(&main.project, "crates_beta", "Not committed yet.", "manual");
    update_ok(&sb, main);
    let index = index_of(&main.project);
    let beta = subsystem(&index, "crates_beta").unwrap();
    assert_eq!(beta["summary"], "Not committed yet.");
    assert_recovered(&sb, main);
}

#[test]
fn a_card_without_readable_index_versions_is_left_alone() {
    let (sb, places) = two_branches_in_one_subsystem("no_versions");
    let main = &places[0];
    git_conflicts(&sb, &main.repo, &["merge", "--squash", "one"]);
    let ours = sb.git(&main.repo, &["show", &format!("HEAD:{INDEX}")]);
    fs::write(main.project.join(INDEX), ours).unwrap();
    sb.git(&main.repo, &["add", INDEX]);
    let card = fs::read(main.project.join(ALPHA_CARD)).unwrap();
    let out = update_ok(&sb, main);
    assert!(
        out.contains("subsystems/crates_alpha.md: cannot tell a hand edit"),
        "{out}"
    );
    assert_eq!(fs::read(main.project.join(ALPHA_CARD)).unwrap(), card);
}

#[test]
fn a_committed_card_about_conflicts_is_not_a_conflict() {
    const BETA_CARD: &str = ".context-init/knowledge/subsystems/crates_beta.md";
    let sb = Sandbox::new("marker_text");
    let places = build_places(&sb, &cargo_workspace(), false);
    let main = &places[0];
    append(
        &main.repo,
        BETA_CARD,
        "\n```\n<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> x\n```\n",
    );
    sb.git(&main.repo, &["add", "-A"]);
    sb.git(&main.repo, &["commit", "-q", "-m", "about conflicts"]);
    let card = fs::read(main.project.join(BETA_CARD)).unwrap();
    let quiet = || {
        let (ok, out) = check_ok(&sb, main, false);
        assert!(ok, "{out}");
        let before = snapshot(&main.project);
        let out = update_ok(&sb, main);
        assert!(!out.contains("merge conflict"), "{out}");
        assert!(diff_of(&before, &snapshot(&main.project)).is_empty());
    };
    quiet();

    branch(&sb, main, "unrelated", |r| {
        write_file(r, "notes.txt", "notes\n")
    });
    sb.git(&main.repo, &["switch", "-q", "main"]);
    sb.git(
        &main.repo,
        &["merge", "-q", "--no-commit", "--no-ff", "unrelated"],
    );
    quiet();
    sb.git(&main.repo, &["merge", "--abort"]);

    for name in ["one", "two"] {
        branch(&sb, main, name, |r| {
            write_file(r, &format!("crates/alpha/src/{name}.rs"), "pub fn x() {}\n")
        });
    }
    git_conflicts(&sb, &main.repo, &["merge", "--no-edit", "one"]);
    update_ok(&sb, main);
    assert_eq!(marked_files(&main.project), vec![BETA_CARD.to_string()]);
    assert_eq!(fs::read(main.project.join(BETA_CARD)).unwrap(), card);
    let (ok, out) = check_ok(&sb, main, false);
    assert!(ok, "{out}");
}

#[test]
fn a_source_resolved_with_marker_text_needs_git_add() {
    let sb = Sandbox::new("marker_source");
    let places = build_places(&sb, &cargo_workspace(), false);
    let main = &places[0];
    for name in ["one", "two"] {
        branch(&sb, main, name, |r| {
            replace_in(r, "crates/alpha/src/lib.rs", "BODY_V1", name);
            write_file(r, &format!("crates/alpha/src/{name}.rs"), "pub fn x() {}\n");
        });
    }
    git_conflicts(&sb, &main.repo, &["merge", "--no-edit", "one"]);
    write_file(
        &main.repo,
        "crates/alpha/src/lib.rs",
        "pub mod inner;\n/*\n<<<<<<< example\n>>>>>>> x\n*/\npub fn run() {}\n",
    );
    let out = sb.tool(&main.project, &["update", "--prune", "--compact"], false);
    assert!(!out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("git add"), "{}", text(&out));
    sb.git(&main.repo, &["add", "crates/alpha/src/lib.rs"]);
    update_ok(&sb, main);
    assert_recovered(&sb, main);
}

#[test]
fn recovery_handles_a_base_committed_with_markers() {
    for later_merge in [false, true] {
        let (sb, places) = two_branches_in_one_subsystem("committed_markers");
        let main = &places[0];
        branch(&sb, main, "unrelated", |r| {
            write_file(r, "notes.txt", "notes\n")
        });
        sb.git(&main.repo, &["switch", "-q", "two"]);
        git_conflicts(&sb, &main.repo, &["merge", "--no-edit", "one"]);
        sb.git(&main.repo, &["add", "-A"]);
        sb.git(&main.repo, &["commit", "-q", "-m", "markers"]);
        assert!(marked_files(&main.project).contains(&ALPHA_CARD.to_string()));
        if later_merge {
            sb.git(
                &main.repo,
                &["merge", "-q", "--no-commit", "--no-ff", "unrelated"],
            );
        }
        update_ok(&sb, main);
        assert_recovered(&sb, main);
        let index = fs::read_to_string(main.project.join(INDEX)).unwrap();
        assert!(index.contains("alpha/src/one.rs") && index.contains("alpha/src/two.rs"));
    }
}

#[test]
fn recovery_merges_an_entry_field_by_field() {
    let sb = Sandbox::new("merge_fields");
    let places = build_places(&sb, &cargo_workspace(), false);
    let main = &places[0];
    branch(&sb, main, "one", |r| {
        write_file(r, "crates/alpha/src/one.rs", "pub fn one() {}\n");
        describe(r, "crates_alpha", "Alpha from an agent.", "agent");
        let mut index = index_of(r);
        let alpha = index["subsystems"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|s| s["id"] == "crates_alpha")
            .unwrap();
        alpha["tags"]
            .as_array_mut()
            .unwrap()
            .push("from-one".into());
        write_file(r, INDEX, &format!("{index:#}\n"));
    });
    branch(&sb, main, "two", |r| {
        write_file(r, "crates/alpha/src/two.rs", "pub fn two() {}\n");
        describe(r, "crates_alpha", "Alpha by hand.", "manual");
    });
    git_conflicts(&sb, &main.repo, &["merge", "--no-edit", "one"]);
    let out = update_ok(&sb, main);
    assert!(out.contains("Alpha from an agent."), "{out}");
    let index = index_of(&main.project);
    let alpha = subsystem(&index, "crates_alpha").unwrap();
    assert_eq!(alpha["summary"], "Alpha by hand.");
    let tags = alpha["tags"].as_array().unwrap();
    assert!(tags.iter().any(|t| t == "from-one"), "{tags:?}");
    assert_recovered(&sb, main);
}

#[test]
fn recovery_keeps_an_entry_whose_sources_the_merge_restored() {
    let sb = Sandbox::new("merge_restore");
    let places = build_places(&sb, &cargo_workspace(), false);
    let main = &places[0];
    describe(&main.project, "crates_beta", "Beta by hand.", "manual");
    update_ok(&sb, main);
    sb.git(&main.repo, &["add", "-A"]);
    sb.git(&main.repo, &["commit", "-q", "-m", "describe beta"]);
    branch(&sb, main, "gone", |r| {
        fs::remove_dir_all(r.join("crates/beta")).unwrap();
        write_file(r, "crates/alpha/src/one.rs", "pub fn one() {}\n");
    });
    branch(&sb, main, "kept", |r| {
        write_file(r, "crates/alpha/src/two.rs", "pub fn two() {}\n")
    });
    for (into, from) in [("kept", "gone"), ("gone", "kept")] {
        sb.git(&main.repo, &["switch", "-q", into]);
        git_conflicts(&sb, &main.repo, &["merge", "--no-edit", from]);
        sb.git(&main.repo, &["checkout", "kept", "--", "crates/beta"]);
        update_ok(&sb, main);
        let index = index_of(&main.project);
        let beta = subsystem(&index, "crates_beta").unwrap();
        assert_eq!(beta["summary"], "Beta by hand.", "{from} into {into}");
        assert_eq!(beta["summary_source"], "manual", "{from} into {into}");
        assert_recovered(&sb, main);
        sb.git(&main.repo, &["reset", "-q", "--hard"]);
    }
}

const BETA_CARD: &str = ".context-init/knowledge/subsystems/crates_beta.md";

/// Replaces the summary paragraph of the card of `id`, as a person editing the card would.
fn edit_card_summary(root: &Path, card: &str, id: &str, to: &str) {
    let summary = subsystem(&index_of(root), id).unwrap()["summary"]
        .as_str()
        .unwrap()
        .to_string();
    replace_in(root, card, &summary, to);
}

/// The card of alpha with its hand-written summary and the files of both branches, and still
/// refreshed by `update`.
#[test]
fn recovery_keeps_a_hand_written_card_header() {
    let sb = Sandbox::new("merge_header");
    let places = build_places(&sb, &cargo_workspace(), false);
    let main = &places[0];
    branch(&sb, main, "header", |r| {
        write_file(r, "crates/alpha/src/one.rs", "pub fn one() {}\n");
        edit_card_summary(r, ALPHA_CARD, "crates_alpha", "Alpha, in my own words.");
    });
    branch(&sb, main, "file", |r| {
        write_file(r, "crates/alpha/src/two.rs", "pub fn two() {}\n")
    });
    for (into, from) in [("file", "header"), ("header", "file")] {
        sb.git(&main.repo, &["switch", "-q", into]);
        git_conflicts(&sb, &main.repo, &["merge", "--no-edit", from]);
        assert!(marked_files(&main.project).contains(&ALPHA_CARD.to_string()));
        update_ok(&sb, main);
        assert_recovered(&sb, main);
        write_file(
            &main.repo,
            "crates/alpha/src/three.rs",
            "pub fn three() {}\n",
        );
        sb.git(&main.repo, &["add", "-A"]);
        update_ok(&sb, main);
        let card = fs::read_to_string(main.project.join(ALPHA_CARD)).unwrap();
        for text in ["Alpha, in my own words.", "one.rs", "two.rs", "three.rs"] {
            assert!(card.contains(text), "{from} into {into}: {text}\n{card}");
        }
        sb.git(&main.repo, &["reset", "-q", "--hard"]);
    }
}

#[test]
fn recovery_merges_card_headers_field_by_field() {
    let sb = Sandbox::new("merge_header_fields");
    let places = build_places(&sb, &cargo_workspace(), false);
    let main = &places[0];
    branch(&sb, main, "title", |r| {
        write_file(r, "crates/alpha/src/one.rs", "pub fn one() {}\n");
        let name = subsystem(&index_of(r), "crates_alpha").unwrap()["name"].clone();
        let title = format!("# Подсистема: {} (L1)", name.as_str().unwrap());
        replace_in(r, ALPHA_CARD, &title, "# Подсистема: My title (L1)");
    });
    branch(&sb, main, "tags", |r| {
        write_file(r, "crates/alpha/src/two.rs", "pub fn two() {}\n");
        replace_in(r, ALPHA_CARD, "> **Теги:** ", "> **Теги:** my-tag, ");
    });
    git_conflicts(&sb, &main.repo, &["merge", "--no-edit", "title"]);
    update_ok(&sb, main);
    assert_recovered(&sb, main);
    let card = fs::read_to_string(main.project.join(ALPHA_CARD)).unwrap();
    for text in [
        "# Подсистема: My title (L1)",
        "my-tag, ",
        "one.rs",
        "two.rs",
    ] {
        assert!(card.contains(text), "{text}\n{card}");
    }
}

#[test]
fn recovery_reports_the_card_summary_it_drops() {
    let sb = Sandbox::new("merge_header_both");
    let places = build_places(&sb, &cargo_workspace(), false);
    let main = &places[0];
    for name in ["one", "two"] {
        branch(&sb, main, name, |r| {
            write_file(r, &format!("crates/alpha/src/{name}.rs"), "pub fn x() {}\n");
            let summary = format!("Summary of branch {name}.");
            edit_card_summary(r, ALPHA_CARD, "crates_alpha", &summary);
        });
    }
    git_conflicts(&sb, &main.repo, &["merge", "--no-edit", "one"]);
    let out = update_ok(&sb, main);
    assert!(out.contains("Summary of branch one."), "{out}");
    assert_recovered(&sb, main);
    let card = fs::read_to_string(main.project.join(ALPHA_CARD)).unwrap();
    assert!(card.contains("Summary of branch two."), "{card}");
}

#[test]
fn recovery_leaves_a_card_body_and_header_edit_to_a_person() {
    let sb = Sandbox::new("merge_body_header");
    let places = build_places(&sb, &cargo_workspace(), false);
    let main = &places[0];
    branch(&sb, main, "body", |r| {
        write_file(r, "crates/alpha/src/one.rs", "pub fn one() {}\n");
        replace_in(
            r,
            ALPHA_CARD,
            "| `crates/alpha/src/lib.rs`",
            "| see lib.rs `crates/alpha/src/lib.rs`",
        );
        append(r, ALPHA_CARD, "\nA note in the body.\n");
    });
    branch(&sb, main, "header", |r| {
        write_file(r, "crates/alpha/src/two.rs", "pub fn two() {}\n");
        edit_card_summary(r, ALPHA_CARD, "crates_alpha", "Alpha, in my own words.");
    });
    for (into, from) in [("header", "body"), ("body", "header")] {
        sb.git(&main.repo, &["switch", "-q", into]);
        git_conflicts(&sb, &main.repo, &["merge", "--no-edit", from]);
        let out = update_ok(&sb, main);
        assert!(out.contains("crates_alpha.md"), "{from} into {into}: {out}");
        assert_eq!(marked_files(&main.project), vec![ALPHA_CARD.to_string()]);
        let (ok, out) = check_ok(&sb, main, false);
        assert!(!ok, "{out}");
        sb.git(&main.repo, &["reset", "-q", "--hard"]);
    }
}

#[test]
fn recovery_restores_a_hand_edited_card_deleted_in_one_branch() {
    for body in [true, false] {
        let sb = Sandbox::new("merge_restore_card");
        let places = build_places(&sb, &cargo_workspace(), false);
        let main = &places[0];
        if body {
            append(&main.repo, BETA_CARD, "\nBeta by hand.\n");
        } else {
            edit_card_summary(&main.repo, BETA_CARD, "crates_beta", "Beta by hand.");
        }
        update_ok(&sb, main);
        sb.git(&main.repo, &["add", "-A"]);
        sb.git(&main.repo, &["commit", "-q", "-m", "edit beta"]);
        branch(&sb, main, "gone", |r| {
            fs::remove_dir_all(r.join("crates/beta")).unwrap();
            write_file(r, "crates/alpha/src/one.rs", "pub fn one() {}\n");
        });
        branch(&sb, main, "kept", |r| {
            write_file(r, "crates/alpha/src/two.rs", "pub fn two() {}\n")
        });
        for (into, from) in [("kept", "gone"), ("gone", "kept")] {
            sb.git(&main.repo, &["switch", "-q", into]);
            git_conflicts(&sb, &main.repo, &["merge", "--no-edit", from]);
            sb.git(&main.repo, &["checkout", "kept", "--", "crates/beta"]);
            update_ok(&sb, main);
            let card = fs::read_to_string(main.project.join(BETA_CARD)).unwrap();
            assert!(
                card.contains("Beta by hand."),
                "{body} {from} into {into}\n{card}"
            );
            assert_recovered(&sb, main);
            sb.git(&main.repo, &["reset", "-q", "--hard"]);
        }
    }
}

#[test]
fn a_failed_card_removal_still_reports_what_was_dropped() {
    use std::os::unix::fs::PermissionsExt;
    let sb = Sandbox::new("merge_removal_fails");
    let places = build_places(&sb, &cargo_workspace(), false);
    let main = &places[0];
    for name in ["one", "two"] {
        branch(&sb, main, name, |r| {
            write_file(r, &format!("crates/alpha/src/{name}.rs"), "pub fn x() {}\n");
            describe(r, "crates_beta", &format!("Beta of {name}."), "manual");
        });
    }
    git_conflicts(&sb, &main.repo, &["merge", "--no-edit", "one"]);
    let cards = main.project.join(".context-init/knowledge/subsystems");
    fs::set_permissions(&cards, fs::Permissions::from_mode(0o555)).unwrap();
    let out = sb.tool(&main.project, &["update", "--prune", "--compact"], false);
    fs::set_permissions(&cards, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(!out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("Beta of one."), "{}", text(&out));
}

const AGENTS_CONFLICT: &str = "AGENTS.md: unresolved merge conflict; resolve it by hand";
const INTRO: &str = "Данный проект настроен для автономной работы ассистентов.";
const SECTION_END: &str = "Перечень подсистем здесь не дублируется";

/// Merges branch `one` into `two` with `git merge <how>`, each with its own `change` to
/// `AGENTS.md`, without running the tool on them: it would restore the section.
fn agents_md_merge(tag: &str, how: &str, change: impl Fn(&Path, &str)) -> (Sandbox, Vec<Place>) {
    let sb = Sandbox::new(tag);
    let places = build_places(&sb, &cargo_workspace(), false);
    let repo = &places[0].repo;
    for name in ["one", "two"] {
        sb.git(repo, &["switch", "-q", "-c", name, "main"]);
        change(repo, name);
        sb.git(repo, &["commit", "-q", "-am", name]);
    }
    git_conflicts(&sb, repo, &["merge", how, "one"]);
    (sb, places)
}

/// One hunk with the section heading on both sides.
fn change_around_the_heading(r: &Path, name: &str) {
    replace_in(r, "AGENTS.md", INTRO, &format!("Intro of {name}."));
    replace_in(r, "AGENTS.md", "(OpenViking L0-L2)", &format!("({name})"));
}

/// The conflict reaches outside the generated section, so it stays as it is and is named.
fn assert_agents_md_left_to_a_person(sb: &Sandbox, place: &Place) {
    let path = place.project.join("AGENTS.md");
    let before = fs::read_to_string(&path).unwrap();
    let out = update_ok(sb, place);
    assert!(out.contains(AGENTS_CONFLICT), "{out}");
    assert!(!out.contains("recovered the knowledge base"), "{out}");
    assert_eq!(fs::read_to_string(&path).unwrap(), before);
    let (ok, out) = check_ok(sb, place, false);
    assert!(!ok && out.contains(AGENTS_CONFLICT), "{out}");
}

#[test]
fn update_leaves_an_agents_md_conflict_around_the_section_heading() {
    let (sb, places) = agents_md_merge("agents_heading", "--no-edit", change_around_the_heading);
    assert_agents_md_left_to_a_person(&sb, &places[0]);
}

#[test]
fn update_never_tears_a_hunk_with_the_heading_on_both_sides() {
    // A squash merge leaves no operation in progress: only the text tells.
    let (sb, places) = agents_md_merge("agents_squash", "--squash", change_around_the_heading);
    let main = &places[0];
    sb.git(&main.repo, &["add", "-A"]);
    let text = fs::read_to_string(main.project.join("AGENTS.md")).unwrap();
    let hunk = text.split_once("<<<<<<< ").unwrap().1;
    let hunk = hunk.split_once(">>>>>>> ").unwrap().0;
    let (ours, theirs) = hunk.split_once("\n=======\n").unwrap();
    for side in [ours, theirs] {
        assert!(side.contains("## 🗺 Архитектурная карта"), "{text}");
    }
    assert_agents_md_left_to_a_person(&sb, main);
}

#[test]
fn update_leaves_an_agents_md_conflict_running_past_the_section() {
    let (sb, places) = agents_md_merge("agents_end", "--no-edit", |r, name| {
        replace_in(r, "AGENTS.md", SECTION_END, &format!("Список {name}"));
        append(r, "AGENTS.md", &format!("\n## Notes of {name}\n"));
    });
    assert_agents_md_left_to_a_person(&sb, &places[0]);
}

#[test]
fn update_resolves_an_agents_md_conflict_inside_the_section() {
    let (sb, places) = agents_md_merge("agents_inside", "--no-edit", |r, name| {
        replace_in(r, "AGENTS.md", SECTION_END, &format!("Список {name}"));
    });
    let main = &places[0];
    let (ok, out) = check_ok(&sb, main, false);
    assert!(!ok, "{out}");
    let out = update_ok(&sb, main);
    assert!(!out.contains(AGENTS_CONFLICT), "{out}");
    assert_recovered(&sb, main);
}

#[test]
fn committed_marker_text_in_agents_md_is_not_a_conflict() {
    let sb = Sandbox::new("agents_text");
    let places = build_places(&sb, &cargo_workspace(), false);
    let main = &places[0];
    // Balanced, then not: neither is something the generator tore.
    for text in [
        "\n## Conflicts\n\n<<<<<<< ours\n=======\n>>>>>>> theirs\n",
        "\n<<<<<<< a line quoted alone\n",
    ] {
        append(&main.repo, "AGENTS.md", text);
        sb.git(&main.repo, &["commit", "-q", "-am", "explain conflicts"]);
        let before = snapshot(&main.project);
        let (ok, out) = check_ok(&sb, main, false);
        assert!(ok, "{out}");
        let out = update_ok(&sb, main);
        assert!(!out.contains("merge conflict"), "{out}");
        assert_eq!(snapshot(&main.project), before);
    }
}

#[test]
fn a_failure_after_the_recovery_still_reports_what_was_dropped() {
    let sb = Sandbox::new("merge_late_failure");
    let places = build_places(&sb, &cargo_workspace(), false);
    let main = &places[0];
    for name in ["one", "two"] {
        branch(&sb, main, name, |r| {
            write_file(r, &format!("crates/alpha/src/{name}.rs"), "pub fn x() {}\n");
            describe(r, "crates_alpha", &format!("Alpha of {name}."), "manual");
        });
    }
    git_conflicts(&sb, &main.repo, &["merge", "--no-edit", "one"]);
    // A non-empty directory in place of the file: only the write after the recovery fails.
    let commands = main.project.join(".context-init/knowledge/cli/commands.md");
    fs::remove_file(&commands).unwrap();
    write_file(&commands, "keep", "");
    let out = sb.tool(&main.project, &["update", "--prune", "--compact"], false);
    let out_text = text(&out);
    assert!(!out.status.success(), "{out_text}");
    assert!(out_text.contains("Alpha of one."), "{out_text}");
}

#[test]
fn a_nested_knowledge_base_in_conflict_does_not_block_the_outer_one() {
    const NESTED: &str = "crates/beta/.context-init/knowledge/L0_index.md";
    let sb = Sandbox::new("nested_base");
    let places = build_places(&sb, &cargo_workspace(), false);
    let main = &places[0];
    for name in ["one", "two"] {
        branch(&sb, main, name, |r| {
            write_file(r, &format!("crates/alpha/src/{name}.rs"), "pub fn x() {}\n");
            write_file(r, NESTED, &format!("# Base of {name}\n"));
        });
    }
    git_conflicts(&sb, &main.repo, &["merge", "--no-edit", "one"]);
    let nested = fs::read_to_string(main.repo.join(NESTED)).unwrap();
    assert!(nested.contains("<<<<<<< "), "{nested}");
    update_ok(&sb, main);
    assert_eq!(marked_files(&main.project), Vec::<String>::new());
    // Its own project recovers it.
    assert_eq!(fs::read_to_string(main.repo.join(NESTED)).unwrap(), nested);
}
