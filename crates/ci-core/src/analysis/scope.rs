//! File scope shared by `scan` and the detector (D9): `.gitignore` rules plus the `[scope]`
//! globs. A single walk decides which files and directories exist for the whole analysis, so
//! `scan`, `init`, `update` and `pack` always agree. Symlinks are never followed or listed,
//! so nothing outside the project root can leak in.

use crate::analysis::detector::IGNORED_DIRS;
use crate::analysis::file_kind::{self, canonical_file_ext};
use crate::config::ScopeConfig;

pub const ALWAYS_IGNORED_RUNTIME_DIRS: &[&str] = &[
    ".git",
    ".context-init",
    "node_modules",
    "target",
    ".venv",
    "venv",
    ".cache",
    ".worktrees",
    ".claude/worktrees",
];
use anyhow::{Context, Result};
use globset::{Glob, GlobSet, GlobSetBuilder};
use ignore::WalkBuilder;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const IGNORED_LOCK_AND_ARTIFACT_FILES: &[&str] = &[
    "Cargo.lock",
    "pnpm-lock.yaml",
    "package-lock.json",
    "yarn.lock",
    "bun.lock",
    "bun.lockb",
    "uv.lock",
    "poetry.lock",
    "Pipfile.lock",
    "composer.lock",
    "Gemfile.lock",
    "flake.lock",
    "skills-lock.json",
    "lazy-lock.json",
];

pub const IGNORED_FILE_SUFFIXES: &[&str] = &[
    ".tsbuildinfo",
    ".min.js",
    ".min.css",
    ".bundle.js",
    ".js.map",
    ".css.map",
    ".d.ts.map",
];

pub fn is_ignored_filename(name: &str) -> bool {
    IGNORED_LOCK_AND_ARTIFACT_FILES.contains(&name)
        || IGNORED_FILE_SUFFIXES.iter().any(|suf| name.ends_with(suf))
}

fn explicitly_included(rel: &str, include: &GlobSet) -> bool {
    !include.is_empty() && include.is_match(rel)
}

/// Whether some `include` pattern names `rel_dir` literally: the pattern's leading segments
/// without `*?[{` equal `rel_dir` or continue it. Hidden and [`IGNORED_DIRS`] directories
/// open only this way; `**/*` does not open them. The walk goes top-down, so parents need no
/// check of their own.
fn include_names_dir(rel_dir: &str, patterns: &[String]) -> bool {
    patterns.iter().any(|pat| {
        let mut rest = pat.trim().trim_start_matches("./");
        for segment in rel_dir.split('/') {
            let (head, tail) = rest.split_once('/').unwrap_or((rest, ""));
            if head != segment || head.contains(['*', '?', '[', '{']) {
                return false;
            }
            rest = tail;
        }
        true
    })
}

/// A hidden or service directory that no `include` pattern names (see [`include_names_dir`]).
fn is_closed_dir(name: &str, rel: &str, patterns: &[String]) -> bool {
    (name.starts_with('.') || IGNORED_DIRS.contains(&name)) && !include_names_dir(rel, patterns)
}

/// Whether `include` reaches into `rel_dir`: decides only which nested Git clones open.
fn include_allows_dir_traversal(rel_dir: &str, patterns: &[String]) -> bool {
    for pat in patterns {
        let pat = pat.trim().trim_start_matches("./").trim_matches('/');
        if pat.is_empty() {
            continue;
        }
        let segments: Vec<&str> = pat.split('/').collect();
        // A pattern starting with a wildcard reaches into no nested clone.
        if segments[0].contains('*')
            || segments[0].contains('?')
            || segments[0].contains('[')
            || segments[0].contains('{')
        {
            continue;
        }

        let mut lit_segments = Vec::new();
        let mut has_wildcard_after = false;
        for &seg in &segments {
            if seg.contains('*') || seg.contains('?') || seg.contains('[') || seg.contains('{') {
                has_wildcard_after = true;
                break;
            }
            lit_segments.push(seg);
        }

        if lit_segments.is_empty() {
            continue;
        }

        let lit_prefix = lit_segments.join("/");
        if rel_dir == lit_prefix {
            return true;
        }
        if lit_prefix.starts_with(&format!("{rel_dir}/")) {
            return true;
        }
        if has_wildcard_after && rel_dir.starts_with(&format!("{lit_prefix}/")) {
            return true;
        }
    }
    false
}

fn glob_set(patterns: &[String]) -> Result<GlobSet> {
    let mut builder = GlobSetBuilder::new();
    for pat in patterns {
        let pat = pat.trim().trim_start_matches("./");
        let glob = Glob::new(pat).with_context(|| format!("Invalid scope glob '{pat}'"))?;
        builder.add(glob);
    }
    Ok(builder.build()?)
}

/// Fails when a `[scope]` glob does not compile, without touching the file system.
pub fn validate_scope(scope: &ScopeConfig) -> Result<()> {
    glob_set(&scope.include)?;
    glob_set(&scope.exclude)?;
    Ok(())
}

/// Paths Git tracks below a project root (index entries: staged files count, untracked and
/// ignored ones do not).
#[derive(Debug, Clone, Default)]
pub struct TrackedFiles {
    files: HashSet<String>,
    dirs: HashSet<String>,
    /// Submodule paths (gitlinks): everything below them counts as tracked.
    gitlinks: Vec<String>,
}

impl TrackedFiles {
    /// Tracked paths below `root`, relative to it. `Ok(None)` when no filter applies: `root`
    /// is not inside a Git work tree, `HEAD` is unborn, or Git tracks nothing below `root`
    /// (a project nested in a foreign repository). An error when Git is there but fails.
    pub fn load(root: &Path) -> Result<Option<Self>> {
        use std::process::Command;
        let run = |args: &[&str]| {
            Command::new("git")
                .arg("-C")
                .arg(root)
                .args(["-c", "core.quotepath=off"])
                .args(args)
                .output()
        };
        let inside = match run(&["rev-parse", "--is-inside-work-tree"]) {
            Ok(out) => out,
            // No git binary: nothing to filter by.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e).context("failed to run git"),
        };
        if !inside.status.success() || String::from_utf8_lossy(&inside.stdout).trim() != "true" {
            // Not a work tree, or a bare/foreign directory: keep every file. A repository Git
            // refuses to open (`safe.directory`) is reported instead of silently unfiltered.
            let stderr = String::from_utf8_lossy(&inside.stderr);
            if stderr.contains("dubious ownership") {
                anyhow::bail!("git refuses to open {}: {}", root.display(), stderr.trim());
            }
            return Ok(None);
        }
        if !run(&["rev-parse", "--verify", "--quiet", "HEAD"])
            .context("failed to run git")?
            .status
            .success()
        {
            return Ok(None);
        }
        let out = run(&["ls-files", "-z", "--stage"]).context("failed to run git ls-files")?;
        if !out.status.success() {
            anyhow::bail!(
                "git ls-files failed in {}: {}",
                root.display(),
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        let mut tracked = Self::default();
        for entry in out.stdout.split(|b| *b == 0).filter(|e| !e.is_empty()) {
            let text = String::from_utf8_lossy(entry);
            let Some((meta, path)) = text.split_once('\t') else {
                continue;
            };
            let path = path.replace('\\', "/");
            if meta.starts_with("160000") {
                tracked.gitlinks.push(path.clone());
            }
            let mut ancestor = path.as_str();
            while let Some((parent, _)) = ancestor.rsplit_once('/') {
                if !tracked.dirs.insert(parent.to_string()) {
                    break;
                }
                ancestor = parent;
            }
            tracked.files.insert(path);
        }
        if tracked.files.is_empty() {
            return Ok(None);
        }
        Ok(Some(tracked))
    }

    fn under_gitlink(&self, rel: &str) -> bool {
        self.gitlinks.iter().any(|g| {
            rel == g
                || rel
                    .strip_prefix(g.as_str())
                    .is_some_and(|r| r.starts_with('/'))
        })
    }

    /// Whether the file `rel` is tracked.
    pub fn has_file(&self, rel: &str) -> bool {
        self.files.contains(rel) || self.under_gitlink(rel)
    }

    /// Whether the directory `rel` holds at least one tracked file.
    pub fn has_dir(&self, rel: &str) -> bool {
        self.dirs.contains(rel) || self.under_gitlink(rel)
    }
}

/// Files and directories of a project that pass `.gitignore` and `[scope]`.
#[derive(Debug, Clone)]
pub struct ScopeFilter {
    root: PathBuf,
    files: Vec<String>,
    file_set: HashSet<String>,
    dirs: HashSet<String>,
    /// Set by the Git-scoped build: what Git tracks, for structure probes outside the walk.
    tracked: Option<TrackedFiles>,
    /// Files that passed the other filters but are not tracked (Git-scoped build only).
    skipped_untracked: Vec<String>,
    shebangs: HashMap<String, String>,
}

impl ScopeFilter {
    /// Walks `root` once (respecting `.gitignore`, `.ignore`, `.git/info/exclude`).
    pub fn build(root: &Path, scope: &ScopeConfig) -> Result<Self> {
        Self::build_diagnostic(root, scope, false)
    }

    /// Diagnostic walk that can include hidden dot-directories when `include_hidden` is true.
    pub fn build_diagnostic(
        root: &Path,
        scope: &ScopeConfig,
        include_hidden: bool,
    ) -> Result<Self> {
        let (standard, diagnostic) = Self::build_with_diagnostic(root, scope, include_hidden)?;
        Ok(diagnostic.unwrap_or(standard))
    }

    /// A single walk returning the standard scope and, when `include_hidden` is true, the
    /// diagnostic scope that also descends into hidden dot-directories (and [`IGNORED_DIRS`])
    /// not opened by `[scope].include`. Entries reachable only through such a directory are
    /// left out of the standard scope, so it equals [`ScopeFilter::build`].
    pub fn build_with_diagnostic(
        root: &Path,
        scope: &ScopeConfig,
        include_hidden: bool,
    ) -> Result<(Self, Option<Self>)> {
        Self::walk(root, scope, include_hidden, None)
    }

    /// [`ScopeFilter::build`] restricted to what Git tracks (see [`TrackedFiles::load`]);
    /// identical to `build` when no filter applies. For the pipelines that write or verify
    /// the knowledge base: a file nobody committed or staged must not decide its content.
    pub fn build_git_scoped(root: &Path, scope: &ScopeConfig) -> Result<Self> {
        let tracked = TrackedFiles::load(root)?;
        Ok(Self::walk(root, scope, false, tracked)?.0)
    }

    fn walk(
        root: &Path,
        scope: &ScopeConfig,
        include_hidden: bool,
        tracked: Option<TrackedFiles>,
    ) -> Result<(Self, Option<Self>)> {
        let include = glob_set(&scope.include)?;
        let exclude = glob_set(&scope.exclude)?;
        let extensions: HashSet<String> = scope
            .extensions
            .iter()
            .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
            .filter(|e| !e.is_empty())
            .collect();

        let inc = Arc::new(include.clone());
        let scope_patterns: Arc<Vec<String>> = Arc::new(scope.include.clone());
        let root_buf = root.to_path_buf();
        let walker = WalkBuilder::new(root)
            .hidden(false)
            .git_global(false)
            .require_git(false)
            .follow_links(false)
            .filter_entry(move |entry| {
                let name = entry.file_name().to_string_lossy();
                if name == ".git" {
                    return false;
                }
                let depth = entry.depth();
                if depth == 0 {
                    return true;
                }
                let Ok(rel_path) = entry.path().strip_prefix(&root_buf) else {
                    return true;
                };
                let rel = rel_path.to_string_lossy().replace('\\', "/");
                let is_dir = entry.file_type().is_some_and(|t| t.is_dir());
                if is_dir {
                    if ALWAYS_IGNORED_RUNTIME_DIRS
                        .iter()
                        .any(|d| rel == *d || rel.starts_with(&format!("{d}/")))
                    {
                        return false;
                    }
                    if !include_hidden && is_closed_dir(&name, &rel, &scope_patterns) {
                        return false;
                    }
                    if entry.path().join(".git").exists()
                        && !explicitly_included(&rel, &inc)
                        && !include_allows_dir_traversal(&rel, &scope_patterns)
                    {
                        return false;
                    }
                    true
                } else {
                    !(is_ignored_filename(&name) && !explicitly_included(&rel, &inc))
                }
            })
            .build();

        // Diagnostic-only directories: closed ones, or below one. The walk yields a directory
        // before its contents.
        let mut hidden_dirs: HashSet<String> = HashSet::new();
        let mut files = Vec::new();
        let mut dirs = HashSet::new();
        let mut diag_files = Vec::new();
        let mut diag_dirs = HashSet::new();
        let mut shebangs = HashMap::new();
        for entry in walker.flatten() {
            if entry.depth() == 0 {
                continue;
            }
            let Some(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_symlink() {
                continue;
            }
            let Ok(rel) = entry.path().strip_prefix(root) else {
                continue;
            };
            let rel = rel.to_string_lossy().replace('\\', "/");
            let under_hidden = include_hidden && {
                let parent = rel.rsplit_once('/').map_or("", |(p, _)| p);
                hidden_dirs.contains(parent)
            };
            if kind.is_dir() {
                let name = rel.rsplit('/').next().unwrap_or(&rel);
                let is_hidden =
                    include_hidden && (under_hidden || is_closed_dir(name, &rel, &scope.include));
                if include_hidden {
                    diag_dirs.insert(rel.clone());
                }
                if is_hidden {
                    hidden_dirs.insert(rel);
                } else {
                    dirs.insert(rel);
                }
                continue;
            }
            if !kind.is_file() || exclude.is_match(&rel) {
                continue;
            }
            if !include.is_empty() && !include.is_match(&rel) {
                continue;
            }
            if !extensions.is_empty() {
                let canon_ext = canonical_file_ext(&rel);
                let raw_ext = Path::new(&rel)
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(str::to_ascii_lowercase);
                let matches_canon = canon_ext.as_ref().is_some_and(|e| extensions.contains(e));
                let matches_raw = raw_ext.as_ref().is_some_and(|e| extensions.contains(e));
                if !matches_canon && !matches_raw {
                    // A script without an extension passes by the language of its shebang.
                    match file_kind::lang_ext(entry.path()) {
                        Some(lang) if extensions.contains(&lang) => {
                            shebangs.insert(rel.clone(), lang);
                        }
                        _ => continue,
                    }
                }
            }
            if include_hidden {
                diag_files.push(rel.clone());
            }
            if !under_hidden {
                files.push(rel);
            }
        }
        let mut skipped_untracked = Vec::new();
        if let Some(t) = &tracked {
            let (kept, skipped): (Vec<String>, Vec<String>) =
                files.into_iter().partition(|f| t.has_file(f));
            files = kept;
            skipped_untracked = skipped;
            dirs.retain(|d| t.has_dir(d));
        }
        let mut standard = Self::from_parts(root, files, dirs);
        standard.tracked = tracked;
        skipped_untracked.sort();
        standard.skipped_untracked = skipped_untracked;
        let diagnostic = include_hidden.then(|| {
            let mut diagnostic = Self::from_parts(root, diag_files, diag_dirs);
            diagnostic.shebangs.clone_from(&shebangs);
            diagnostic
        });
        standard.shebangs = shebangs;
        Ok((standard, diagnostic))
    }

    fn from_parts(root: &Path, mut files: Vec<String>, dirs: HashSet<String>) -> Self {
        files.sort();
        let file_set = files.iter().cloned().collect();
        Self {
            root: root.to_path_buf(),
            files,
            file_set,
            dirs,
            tracked: None,
            skipped_untracked: Vec::new(),
            shebangs: HashMap::new(),
        }
    }

    /// Files that would be in scope but are not tracked by Git, sorted (empty unless built
    /// with [`ScopeFilter::build_git_scoped`]).
    pub fn skipped_untracked(&self) -> &[String] {
        &self.skipped_untracked
    }

    /// Languages of the files without an extension that `scope.extensions` let through.
    pub(crate) fn shebangs(&self) -> &HashMap<String, String> {
        &self.shebangs
    }

    /// Whether `path` exists and, in a Git-scoped build, is tracked (a directory: holds a
    /// tracked file). Structure probes of the detector go through these four methods so an
    /// untracked manifest or directory cannot change the result.
    fn visible(&self, path: &Path, is_dir: bool) -> bool {
        let Some(tracked) = &self.tracked else {
            return true;
        };
        match self.rel(path) {
            Some(rel) if rel.is_empty() => true,
            Some(rel) if is_dir => tracked.has_dir(&rel),
            Some(rel) => tracked.has_file(&rel),
            None => false,
        }
    }

    /// `path.exists()` seen through the Git scope.
    pub fn exists(&self, path: &Path) -> bool {
        self.is_dir(path) || self.is_file(path)
    }

    /// `path.is_dir()` seen through the Git scope.
    pub fn is_dir(&self, path: &Path) -> bool {
        path.is_dir() && self.visible(path, true)
    }

    /// `path.is_file()` seen through the Git scope.
    pub fn is_file(&self, path: &Path) -> bool {
        path.is_file() && self.visible(path, false)
    }

    /// Children of `dir` visible through the Git scope, sorted by path; empty when `dir`
    /// cannot be read.
    pub fn read_dir(&self, dir: &Path) -> Vec<PathBuf> {
        let Ok(read) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut paths: Vec<PathBuf> = read
            .flatten()
            .map(|e| e.path())
            .filter(|p| self.exists(p))
            .collect();
        paths.sort();
        paths
    }

    /// `fs::read_to_string` that reports an untracked file as missing.
    pub fn read_to_string(&self, path: &Path) -> std::io::Result<String> {
        if !self.is_file(path) {
            return Err(std::io::ErrorKind::NotFound.into());
        }
        std::fs::read_to_string(path)
    }

    /// Files in scope below the relative directory `rel_dir` (`""` = every file), as a
    /// contiguous slice of the sorted [`ScopeFilter::files`] found by binary search.
    pub fn files_under(&self, rel_dir: &str) -> &[String] {
        let rel_dir = rel_dir.trim_matches('/');
        if rel_dir.is_empty() {
            return &self.files;
        }
        let prefix = format!("{rel_dir}/");
        let start = self.files.partition_point(|f| f.as_str() < prefix.as_str());
        let len = self.files[start..].partition_point(|f| f.starts_with(&prefix));
        &self.files[start..start + len]
    }

    /// Project-relative (`/`-separated) form of `path`; `None` when outside the root.
    pub fn relative(&self, path: &Path) -> Option<String> {
        self.rel(path)
    }

    /// Relative (`/`-separated) paths of all files in scope, sorted.
    pub fn files(&self) -> &[String] {
        &self.files
    }

    fn rel(&self, path: &Path) -> Option<String> {
        let rel = path.strip_prefix(&self.root).unwrap_or(path);
        if rel.is_absolute() {
            return None;
        }
        Some(rel.to_string_lossy().replace('\\', "/"))
    }

    pub fn allows_file(&self, path: &Path) -> bool {
        self.rel(path).is_some_and(|r| self.file_set.contains(&r))
    }

    /// The root itself and every directory that survived `.gitignore` are allowed.
    pub fn allows_dir(&self, path: &Path) -> bool {
        match self.rel(path) {
            Some(r) => r.is_empty() || self.dirs.contains(&r),
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scope_extensions_pass_a_script_by_its_language() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::write(root.join("tool"), "#!/usr/bin/env python3\n").unwrap();
        std::fs::write(root.join("run"), "#!/bin/bash\n").unwrap();
        std::fs::write(root.join("LICENSE"), "MIT\n").unwrap();
        std::fs::write(root.join("a.txt"), "#!/usr/bin/python\n").unwrap();
        let config = ScopeConfig {
            extensions: vec!["py".into()],
            ..ScopeConfig::default()
        };
        let scope = ScopeFilter::build(root, &config).unwrap();
        assert_eq!(scope.files(), ["tool"]);
    }

    #[test]
    fn scope_excludes_lockfiles_dot_dirs_and_nested_git_clones() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/lib.rs"), "pub fn ok() {}\n").unwrap();
        std::fs::write(root.join("pnpm-lock.yaml"), "lockfileVersion: '9.0'\n").unwrap();
        std::fs::write(root.join("Cargo.lock"), "version = 3\n").unwrap();
        std::fs::write(root.join("uv.lock"), "version = 1\n").unwrap();
        std::fs::write(root.join("tsconfig.tsbuildinfo"), "{}").unwrap();

        // Unlisted dot-directories (.agent, .changeset, .github)
        std::fs::create_dir_all(root.join(".agent/skills/foo")).unwrap();
        std::fs::write(root.join(".agent/skills/foo/SKILL.md"), "# skill").unwrap();
        std::fs::create_dir_all(root.join(".changeset")).unwrap();
        std::fs::write(root.join(".changeset/config.json"), "{}").unwrap();

        // Nested foreign git clone (docs/OpenViking/.git)
        std::fs::create_dir_all(root.join("docs/OpenViking/.git")).unwrap();
        std::fs::write(root.join("docs/OpenViking/main.py"), "print(1)\n").unwrap();

        let scope = ScopeFilter::build(root, &ScopeConfig::default()).unwrap();
        let files = scope.files();
        assert_eq!(files, &["src/lib.rs".to_string()]);
    }

    #[test]
    fn single_walk_with_diagnostic_matches_separate_walks() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for (rel, text) in [
            ("src/lib.rs", "pub fn ok() {}\n"),
            ("src/.hidden/x.rs", "fn x() {}\n"),
            (".agents/guide.md", "# guide\n"),
            (".agents/deep/more.md", "# more\n"),
            (".config/app/settings.toml", "k = 1\n"),
            ("vendor/dep.rs", "fn dep() {}\n"),
            ("docs/notes.md", "# notes\n"),
            (".gitignore", "ignored/\n"),
            ("ignored/skip.rs", "fn skip() {}\n"),
        ] {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        for scope in [
            ScopeConfig::default(),
            ScopeConfig {
                include: vec![".config/app/**".into(), "src/**".into()],
                ..Default::default()
            },
        ] {
            let (standard, diagnostic) =
                ScopeFilter::build_with_diagnostic(root, &scope, true).unwrap();
            let separate_std = ScopeFilter::build(root, &scope).unwrap();
            let separate_diag = ScopeFilter::build_diagnostic(root, &scope, true).unwrap();
            let diagnostic = diagnostic.expect("diagnostic scope");
            assert_eq!(standard.files(), separate_std.files(), "{scope:?}");
            assert_eq!(standard.dirs, separate_std.dirs, "{scope:?}");
            assert_eq!(diagnostic.files(), separate_diag.files(), "{scope:?}");
            if scope.include.is_empty() {
                assert!(diagnostic
                    .files()
                    .contains(&".agents/deep/more.md".to_string()));
                assert!(!standard
                    .files()
                    .contains(&".agents/deep/more.md".to_string()));
            }
            let (only_std, none) = ScopeFilter::build_with_diagnostic(root, &scope, false).unwrap();
            assert!(none.is_none());
            assert_eq!(only_std.files(), standard.files());
        }
        let scope = ScopeFilter::build(root, &ScopeConfig::default()).unwrap();
        assert_eq!(scope.files_under("src"), &["src/lib.rs".to_string()]);
        assert_eq!(scope.files_under(""), scope.files());
        assert!(scope.files_under("sr").is_empty());
    }

    #[test]
    fn scope_include_prefix_descends_into_explicit_dot_dir_but_not_wildcard() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join(".config/app")).unwrap();
        std::fs::write(root.join(".config/app/settings.toml"), "key = 1\n").unwrap();
        std::fs::create_dir_all(root.join(".agents")).unwrap();
        std::fs::write(root.join(".agents/secret.md"), "secret\n").unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join(".git/config"), "bare = false\n").unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();

        let explicit_scope = ScopeConfig {
            include: vec![".config/app/**".into()],
            ..Default::default()
        };
        let filter = ScopeFilter::build(root, &explicit_scope).unwrap();
        assert_eq!(filter.files(), &[".config/app/settings.toml".to_string()]);
        assert!(!filter.files().contains(&".git/config".to_string()));

        let wildcard_scope = ScopeConfig {
            include: vec!["**/*.toml".into(), "**/*.md".into()],
            ..Default::default()
        };
        let filter2 = ScopeFilter::build(root, &wildcard_scope).unwrap();
        assert!(!filter2
            .files()
            .contains(&".config/app/settings.toml".to_string()));
        assert!(!filter2.files().contains(&".agents/secret.md".to_string()));
        assert!(!filter2.files().contains(&".git/config".to_string()));
    }

    #[test]
    fn hidden_and_service_dirs_open_only_when_named_literally() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for rel in [
            "src/a.py",
            ".agents/t/a.py",
            ".agents/t/node_modules/m.js",
            ".agents/.cache/c.py",
            "vendor/lib/v.py",
            "sub/.hidden/h.py",
            ".tools/x.py",
        ] {
            write(root, rel, "x = 1\n");
        }
        let cases: [(&[&str], &[&str]); 6] = [
            (&[], &["src/a.py"]),
            (&["**/*"], &["src/a.py"]),
            (&["**/*", ".agents/**"], &[".agents/t/a.py", "src/a.py"]),
            (&["**/*", "vendor/**"], &["src/a.py", "vendor/lib/v.py"]),
            (
                &["**/*", "sub/.hidden/**"],
                &["src/a.py", "sub/.hidden/h.py"],
            ),
            (
                &["**/*", "./.agents/t/*.py"],
                &[".agents/t/a.py", "src/a.py"],
            ),
        ];
        for (include, expected) in cases {
            let scope = ScopeConfig {
                include: include.iter().map(|p| p.to_string()).collect(),
                ..Default::default()
            };
            let filter = ScopeFilter::build(root, &scope).unwrap();
            assert_eq!(filter.files(), expected, "include = {include:?}");
        }
    }

    fn git(root: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(root)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn write(root: &Path, rel: &str, text: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    #[test]
    fn git_scope_drops_untracked_files_and_keeps_staged_ones() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(root, "src/lib.rs", "pub fn a() {}\n");
        write(root, "docs/guide.md", "# Guide\n");
        git(root, &["init", "-q"]);
        git(root, &["add", "-A"]);
        git(root, &["commit", "-q", "-m", "base"]);
        write(root, "src/staged.rs", "pub fn s() {}\n");
        git(root, &["add", "src/staged.rs"]);
        write(root, "src/draft.rs", "pub fn d() {}\n");
        write(root, "notes/idea.md", "# idea\n");
        write(root, "mise.toml", "[tasks.x]\nrun = \"echo\"\n");

        let all = ScopeFilter::build(root, &ScopeConfig::default()).unwrap();
        assert!(all.files().contains(&"src/draft.rs".to_string()));
        assert!(all.skipped_untracked().is_empty());

        let scoped = ScopeFilter::build_git_scoped(root, &ScopeConfig::default()).unwrap();
        assert_eq!(
            scoped.files(),
            &["docs/guide.md", "src/lib.rs", "src/staged.rs"].map(String::from)
        );
        assert_eq!(
            scoped.skipped_untracked(),
            &["mise.toml", "notes/idea.md", "src/draft.rs"].map(String::from)
        );
        // Structure probes agree with the listing: an untracked directory or manifest is absent.
        assert!(!scoped.is_dir(&root.join("notes")));
        assert!(!scoped.exists(&root.join("mise.toml")));
        assert!(scoped.is_dir(&root.join("src")));
        assert!(scoped.read_to_string(&root.join("mise.toml")).is_err());
        let names: Vec<_> = scoped
            .read_dir(&root.join("src"))
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["lib.rs", "staged.rs"]);
    }

    #[test]
    fn git_scope_does_not_filter_without_git_or_on_unborn_head() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(root, "src/lib.rs", "pub fn a() {}\n");
        let plain = ScopeFilter::build_git_scoped(root, &ScopeConfig::default()).unwrap();
        assert_eq!(plain.files(), &["src/lib.rs".to_string()]);
        git(root, &["init", "-q"]);
        git(root, &["add", "-A"]);
        write(root, "src/draft.rs", "pub fn d() {}\n");
        let unborn = ScopeFilter::build_git_scoped(root, &ScopeConfig::default()).unwrap();
        assert_eq!(unborn.files().len(), 2, "{:?}", unborn.files());
        assert!(unborn.skipped_untracked().is_empty());
    }

    #[test]
    fn git_scope_of_a_subdirectory_project_sees_only_its_own_files() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path();
        write(repo, "tools/x.sh", "echo x\n");
        write(repo, "apps/web/src/index.ts", "export const a = 1;\n");
        git(repo, &["init", "-q"]);
        git(repo, &["add", "-A"]);
        git(repo, &["commit", "-q", "-m", "base"]);
        write(repo, "apps/web/src/draft.ts", "export const d = 1;\n");
        let scoped =
            ScopeFilter::build_git_scoped(&repo.join("apps/web"), &ScopeConfig::default()).unwrap();
        assert_eq!(scoped.files(), &["src/index.ts".to_string()]);
        assert_eq!(scoped.skipped_untracked(), &["src/draft.ts".to_string()]);
    }

    #[test]
    fn git_scope_ignores_a_repository_that_tracks_nothing_below_the_root() {
        // A project nested in a foreign repository (`~/.git`): nothing there is tracked, so
        // the filter would drop everything and `--prune` would erase the base.
        let tmp = tempfile::tempdir().unwrap();
        let outer = tmp.path();
        write(outer, "other/file.txt", "x\n");
        git(outer, &["init", "-q"]);
        git(outer, &["add", "-A"]);
        git(outer, &["commit", "-q", "-m", "base"]);
        write(outer, "project/src/lib.rs", "pub fn a() {}\n");
        let scoped =
            ScopeFilter::build_git_scoped(&outer.join("project"), &ScopeConfig::default()).unwrap();
        assert_eq!(scoped.files(), &["src/lib.rs".to_string()]);
    }
}
