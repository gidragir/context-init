//! From a path an agent named to the project, its knowledge base and the subsystem.

use std::path::{Path, PathBuf};

use ci_core::analysis::{repo_knowledge_subpath, REPO_KNOWLEDGE_DIR};
use ci_core::config::{CliOverrides, Config, StorageMode, StoragePaths};
use ci_core::storage::{normalize_path_str, validate_subsystem_id, L0Index};
use ci_mcp::ResolvedProject;

pub(super) fn resolve_target_path(raw_target: &str, cwd_hint: Option<&Path>) -> PathBuf {
    let normalized = raw_target.replace('\\', "/");
    let p = Path::new(&normalized);
    if p.is_absolute() {
        p.to_path_buf()
    } else if let Some(cwd) = cwd_hint {
        cwd.join(p)
    } else {
        p.to_path_buf()
    }
}

/// Normalizes path separators and collapses `.` / `..` segments lexically without requiring
/// the path to exist on disk.
pub(super) fn clean_lexical_path(raw: &str) -> String {
    let norm = normalize_path_str(raw);
    if norm.is_empty() {
        return String::new();
    }

    let (prefix, rest) = if let Some(r) = norm.strip_prefix('/') {
        ("/", r)
    } else {
        let bytes = norm.as_bytes();
        if bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && bytes[2] == b'/'
        {
            (&norm[..3], &norm[3..])
        } else {
            ("", norm.as_str())
        }
    };

    let mut stack: Vec<&str> = Vec::new();
    for seg in rest.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if let Some(last) = stack.last() {
                    if *last != ".." {
                        stack.pop();
                        continue;
                    }
                }
                if prefix.is_empty() {
                    stack.push("..");
                }
            }
            s => stack.push(s),
        }
    }

    if prefix.is_empty() {
        if stack.is_empty() {
            ".".to_string()
        } else {
            stack.join("/")
        }
    } else {
        format!("{prefix}{}", stack.join("/"))
    }
}

/// Canonicalizes `path` when possible, or canonicalizes its deepest existing ancestor and
/// re-attaches the non-existent suffix.
pub(super) fn canonicalize_best_effort(path: &Path) -> Option<PathBuf> {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return Some(canon);
    }
    let mut suffix: Vec<std::ffi::OsString> = Vec::new();
    let mut cur = path;
    loop {
        if cur.exists() {
            let mut base = std::fs::canonicalize(cur).ok()?;
            for part in suffix.into_iter().rev() {
                base.push(part);
            }
            return Some(base);
        }
        let name = cur.file_name()?.to_os_string();
        suffix.push(name);
        cur = cur.parent()?;
    }
}

pub(super) fn clean_path(path: &Path) -> String {
    clean_lexical_path(&path.to_string_lossy())
}

fn strip_any_dir_prefix<'a>(paths: &[&'a str], dir: &Path) -> Option<&'a str> {
    let dir_norm = clean_path(dir);
    let dir_canon_norm = canonicalize_best_effort(dir).map(|c| clean_path(&c));
    for base in [Some(dir_norm.as_str()), dir_canon_norm.as_deref()]
        .into_iter()
        .flatten()
    {
        for p in paths {
            if let Some(rest) = strip_dir_prefix(p, base) {
                return Some(rest);
            }
        }
    }
    None
}

pub(super) fn check_known_knowledge_path(
    raw_norm: &str,
    target_norm: &str,
    target_canon_norm: Option<&str>,
    knowledge_dir: Option<&Path>,
) -> Option<Option<String>> {
    let mut paths = vec![raw_norm, target_norm];
    if let Some(c) = target_canon_norm {
        paths.push(c);
    }

    for p in &paths {
        if let Some(rel) = repo_knowledge_subpath(p) {
            return Some(extract_card_subsystem(rel));
        }
    }

    if let Some(kd) = knowledge_dir {
        if let Some(rel) = strip_any_dir_prefix(&paths, kd) {
            return Some(extract_card_subsystem(rel));
        }
    }

    // Also guard central storage directory even when called without a matching project cwd.
    let central_root = StoragePaths::resolve(None)
        .data_dir
        .join("context-init/projects");
    if let Some(rest) = strip_any_dir_prefix(&paths, &central_root) {
        if let Some((_, after_id)) = rest.split_once('/') {
            if after_id == "knowledge" {
                return Some(None);
            }
            if let Some(rel) = after_id.strip_prefix("knowledge/") {
                return Some(extract_card_subsystem(rel));
            }
        }
    }

    None
}

fn strip_dir_prefix<'a>(path: &'a str, dir: &str) -> Option<&'a str> {
    if path == dir {
        return Some("");
    }
    let with_slash = path.strip_prefix(dir)?;
    with_slash.strip_prefix('/')
}

fn extract_card_subsystem(rel_inside_kb: &str) -> Option<String> {
    let file = rel_inside_kb.strip_prefix("subsystems/")?;
    let id = file.strip_suffix(".md")?;
    validate_subsystem_id(id).ok().map(|()| id.to_string())
}

pub(super) struct ProjectKnowledgeBase {
    pub(super) root: PathBuf,
    pub(super) knowledge_dir: PathBuf,
    pub(super) index: Option<L0Index>,
}

pub(super) fn find_knowledge_base(
    resolved_target: &Path,
    target_canon: Option<&Path>,
    cwd_hint: Option<&Path>,
) -> Option<ProjectKnowledgeBase> {
    let mut start_dirs: Vec<PathBuf> = Vec::new();
    push_start_dir(&mut start_dirs, resolved_target);
    if let Some(c) = target_canon {
        push_start_dir(&mut start_dirs, c);
    }
    if let Some(cwd) = cwd_hint {
        push_unique_dir(&mut start_dirs, cwd);
        if let Ok(canon_cwd) = std::fs::canonicalize(cwd) {
            push_unique_dir(&mut start_dirs, &canon_cwd);
        }
    }

    let mut marker_root: Option<PathBuf> = None;

    for start in &start_dirs {
        for ancestor in start.ancestors() {
            let kb_dir = ancestor.join(REPO_KNOWLEDGE_DIR);
            let idx_path = kb_dir.join("L0_index.json");
            if idx_path.is_file() {
                let index = L0Index::load_from_file(&idx_path).ok();
                return Some(ProjectKnowledgeBase {
                    root: ancestor.to_path_buf(),
                    knowledge_dir: kb_dir,
                    index,
                });
            }
            if marker_root.is_none()
                && (ancestor.join(".context-init.toml").is_file() || ancestor.join(".git").exists())
            {
                marker_root = Some(ancestor.to_path_buf());
            }
        }
    }

    // Fallback for `storage = "central"` without spawning `git` when repo mode is configured.
    let hint_root = marker_root.or_else(|| cwd_hint.map(Path::to_path_buf))?;
    let cfg = Config::load(Some(&hint_root), &CliOverrides::default()).ok()?;
    if cfg.storage != StorageMode::Central {
        return None;
    }
    let project = ResolvedProject::load(hint_root).ok()?;
    let idx_path = project.knowledge_dir.join("L0_index.json");
    let index = if idx_path.is_file() {
        L0Index::load_from_file(&idx_path).ok()
    } else {
        None
    };
    Some(ProjectKnowledgeBase {
        root: project.root,
        knowledge_dir: project.knowledge_dir,
        index,
    })
}

fn push_start_dir(dirs: &mut Vec<PathBuf>, target: &Path) {
    let start = if target.is_dir() {
        Some(target)
    } else {
        target.parent()
    };
    if let Some(dir) = start {
        push_unique_dir(dirs, dir);
    }
}

fn push_unique_dir(dirs: &mut Vec<PathBuf>, dir: &Path) {
    if !dir.as_os_str().is_empty() && !dirs.iter().any(|d| d == dir) {
        dirs.push(dir.to_path_buf());
    }
}

pub(super) fn resolve_subsystem_for_target(
    project_root: &Path,
    resolved_target: &Path,
    target_canon: Option<&Path>,
    index: &L0Index,
) -> Option<String> {
    let rel = relative_to_project(project_root, resolved_target, target_canon)?;
    resolve_subsystem_for_rel_path(index, &rel)
}

pub(super) fn relative_to_project(
    project_root: &Path,
    resolved_target: &Path,
    target_canon: Option<&Path>,
) -> Option<String> {
    let root_norm = clean_path(project_root);
    let target_norm = clean_path(resolved_target);
    if let Some(rel) = strip_dir_prefix(&target_norm, &root_norm).filter(|r| !r.is_empty()) {
        return Some(rel.to_string());
    }

    let root_canon = std::fs::canonicalize(project_root)
        .ok()
        .map(|p| clean_path(&p));
    if let (Some(rc), Some(tc)) = (root_canon, target_canon) {
        let tc_norm = clean_path(tc);
        if let Some(rel) = strip_dir_prefix(&tc_norm, &rc).filter(|r| !r.is_empty()) {
            return Some(rel.to_string());
        }
    }
    None
}

/// The subsystem that lists exactly this file, without the directory fallback.
pub(super) fn exact_subsystem<'a>(index: &'a L0Index, rel: &str) -> Option<&'a str> {
    index
        .subsystems
        .iter()
        .find(|sub| {
            sub.files.iter().any(|f| normalize_path_str(&f.path) == rel)
                || sub
                    .entrypoints
                    .iter()
                    .chain(&sub.key_files)
                    .any(|p| normalize_path_str(p) == rel)
        })
        .map(|sub| sub.id.as_str())
}

fn resolve_subsystem_for_rel_path(index: &L0Index, rel_path: &str) -> Option<String> {
    let target = normalize_path_str(rel_path);
    if target.is_empty() {
        return None;
    }

    // 1. Exact file match in `files`, `entrypoints`, or `key_files`.
    if let Some(id) = exact_subsystem(index, &target) {
        return Some(id.to_string());
    }

    // 2. Fallback for newly created / unlisted files: deepest matching directory prefix.
    let mut dir = target.as_str();
    while let Some((parent, _)) = dir.rsplit_once('/') {
        if parent.is_empty() {
            break;
        }
        let prefix = format!("{parent}/");
        let mut best: Option<(&str, usize, usize)> = None;
        for sub in &index.subsystems {
            let mut direct_hits = 0usize;
            let mut total_hits = 0usize;
            for f in &sub.files {
                let fp = normalize_path_str(&f.path);
                if let Some(rest) = fp.strip_prefix(&prefix) {
                    total_hits += 1;
                    if !rest.contains('/') {
                        direct_hits += 1;
                    }
                }
            }
            if total_hits > 0 {
                let replace = match best {
                    None => true,
                    Some((_, best_direct, best_total)) => {
                        (direct_hits, total_hits) > (best_direct, best_total)
                    }
                };
                if replace {
                    best = Some((&sub.id, direct_hits, total_hits));
                }
            }
        }
        if let Some((id, _, _)) = best {
            return Some(id.to_string());
        }
        dir = parent;
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use ci_core::storage::{SubsystemFile, SubsystemInfo};

    fn sample_index() -> L0Index {
        L0Index {
            subsystems: vec![
                SubsystemInfo {
                    id: "crates_ci-core".to_string(),
                    files: vec![SubsystemFile {
                        path: "crates/ci-core/src/lib.rs".to_string(),
                        is_entrypoint: true,
                        lines: 0,
                    }],
                    ..Default::default()
                },
                SubsystemInfo {
                    id: "crates_ci-core_analysis".to_string(),
                    files: vec![SubsystemFile {
                        path: "crates/ci-core/src/analysis/mod.rs".to_string(),
                        is_entrypoint: true,
                        lines: 0,
                    }],
                    ..Default::default()
                },
                SubsystemInfo {
                    id: "src_cli".to_string(),
                    files: vec![
                        SubsystemFile {
                            path: "src/cli/mod.rs".to_string(),
                            is_entrypoint: true,
                            lines: 0,
                        },
                        SubsystemFile {
                            path: "src/cli/check.rs".to_string(),
                            is_entrypoint: false,
                            lines: 0,
                        },
                    ],
                    ..Default::default()
                },
            ],
            ..Default::default()
        }
    }

    #[test]
    fn clean_lexical_path_collapses_dot_segments_and_slashes() {
        assert_eq!(
            clean_lexical_path(r"C:\repo\src\..\.context-init\knowledge\L0_index.json"),
            "C:/repo/.context-init/knowledge/L0_index.json"
        );
        assert_eq!(
            clean_lexical_path("src/../.context-init/knowledge"),
            ".context-init/knowledge"
        );
        assert_eq!(clean_lexical_path("/a/b/../c/./d.rs"), "/a/c/d.rs");
    }

    #[test]
    fn knowledge_path_blocking_matches_boundaries_only() {
        assert_eq!(
            check_known_knowledge_path(
                ".context-init/knowledge/L0_index.json",
                "/repo/.context-init/knowledge/L0_index.json",
                None,
                None
            ),
            Some(None)
        );
        assert_eq!(
            check_known_knowledge_path(
                "/repo/.context-init/knowledge/subsystems/src_cli.md",
                "/repo/.context-init/knowledge/subsystems/src_cli.md",
                None,
                None
            ),
            Some(Some("src_cli".to_string()))
        );
        assert_eq!(
            check_known_knowledge_path(
                "/repo/.context-init.toml",
                "/repo/.context-init.toml",
                None,
                None
            ),
            None
        );
    }

    #[test]
    fn subsystem_resolution_exact_and_deepest_dir_fallback() {
        let index = sample_index();
        assert_eq!(
            resolve_subsystem_for_rel_path(&index, "src/cli/mod.rs").as_deref(),
            Some("src_cli")
        );
        // Unlisted new file in `src/cli` resolves to `src_cli`.
        assert_eq!(
            resolve_subsystem_for_rel_path(&index, "src/cli/hook.rs").as_deref(),
            Some("src_cli")
        );
        // Deepest parent directory wins over outer crate subsystem.
        assert_eq!(
            resolve_subsystem_for_rel_path(&index, "crates/ci-core/src/analysis/new_mod.rs")
                .as_deref(),
            Some("crates_ci-core_analysis")
        );
        // Unrelated root file does not falsely match.
        assert_eq!(resolve_subsystem_for_rel_path(&index, "README.md"), None);
    }
}
