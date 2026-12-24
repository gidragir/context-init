use crate::analysis::cache::{AnalyzedFileCache, DiskMetricsCache};
use crate::analysis::generator::sanitize_id;
use crate::analysis::lang::mdo;
use crate::analysis::scope::{is_ignored_filename, ScopeFilter};
use crate::analysis::types::{DiscoveredModule, NameSource, ProjectAnalysis};
use crate::config::{ScopeConfig, DEFAULT_SPLIT_THRESHOLD_TOKENS};
use crate::storage::{ProjectCommands, ProjectType, SubsystemFile};
use anyhow::{Context, Result};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(crate) const IGNORED_DIRS: &[&str] = &[
    ".git",
    ".agents",
    ".context-init",
    ".gemini",
    "node_modules",
    "target",
    "dist",
    "build",
    "gradle",
    ".gradle",
    ".idea",
    ".vscode",
    ".cargo",
    "vendor",
    "__pycache__",
    ".venv",
    "venv",
    ".next",
    ".nuxt",
    ".turbo",
    ".cache",
    "coverage",
    ".mypy_cache",
    ".pytest_cache",
    ".ruff_cache",
    ".vault",
    "out",
    ".svelte-kit",
    ".astro",
    ".parcel-cache",
    ".agent",
    ".claude",
    ".cursor",
    ".windsurf",
    ".github",
    ".changeset",
    ".deploy",
    ".impeccable",
    ".ipynb_checkpoints",
    ".Trash-1000",
    ".cargo-cache",
    ".pnpm-store",
    ".sccache",
    ".uv-cache",
];

pub const SOURCE_CODE_EXTENSIONS: &[&str] = &[
    "rs", "py", "ts", "tsx", "js", "jsx", "mjs", "cjs", "mts", "cts", "astro", "vue", "svelte",
    "go", "bsl", "os", "mdo", "java", "kt", "kts", "cs", "c", "cpp", "h", "hpp", "sh", "bash",
    "zsh", "fish", "ps1", "psm1", "lua", "nu", "sql", "prisma", "graphql", "proto", "css", "scss",
];

pub const CONFIG_AND_DOC_EXTENSIONS: &[&str] = &[
    "toml", "yaml", "yml", "json", "xml", "md", "mdc", "kdl", "just",
];

pub const CODE_EXTENSIONS: &[&str] = &[
    "rs", "py", "ts", "tsx", "js", "jsx", "mjs", "cjs", "mts", "cts", "astro", "vue", "svelte",
    "go", "bsl", "os", "mdo", "java", "kt", "kts", "cs", "c", "cpp", "h", "hpp", "sh", "bash",
    "zsh", "fish", "ps1", "psm1", "lua", "nu", "sql", "prisma", "graphql", "proto", "css", "scss",
    "toml", "yaml", "yml", "json", "xml", "md", "mdc", "kdl", "just",
];

pub const MIN_SINGLE_FILE_SUBSYSTEM_TOKENS: usize = 1_000;

/// Fast heuristic BPE token estimation without tiktoken BPE dictionary initialization.
pub fn estimate_tokens_fast(text: &str) -> usize {
    let ascii = text.bytes().filter(|b| b.is_ascii()).count();
    let non_ascii = text.len() - ascii;
    ascii / 3 + non_ascii / 3 + 1
}

/// State shared by the discovery functions of one analysis: the project root, its file
/// scope (`.gitignore` + `[scope]`, D9) and the per-run file metrics. Passed explicitly, so
/// concurrent analyses (and worker threads) never share scope through globals.
struct Ctx<'a> {
    root: &'a Path,
    scope: &'a ScopeFilter,
    cache: &'a AnalyzedFileCache,
}

impl Ctx<'_> {
    /// Project-relative `/`-separated form of `path`.
    fn rel(&self, path: &Path) -> String {
        path.strip_prefix(self.root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/")
    }
}

/// Knobs for [`analyze_project_with`].
#[derive(Debug, Clone)]
pub struct AnalyzeOptions {
    /// Deep AST scan (symbols).
    pub deep: bool,
    /// Prefix detected commands with `rtk`.
    pub with_rtk: bool,
    /// Modules whose source exceeds this many BPE tokens are split into per-module
    /// subsystems (`0` disables splitting).
    pub split_threshold_tokens: usize,
    /// `[scope]` restrictions on top of `.gitignore`.
    pub scope: ScopeConfig,
    /// Look only at files Git tracks (see [`ScopeFilter::build_git_scoped`]). Set by the
    /// pipelines that build, update or check the knowledge base; live reads (`pack`,
    /// `search`, `scan`) keep seeing the working tree.
    pub tracked_only: bool,
}

impl Default for AnalyzeOptions {
    fn default() -> Self {
        Self {
            deep: false,
            with_rtk: false,
            split_threshold_tokens: DEFAULT_SPLIT_THRESHOLD_TOKENS,
            scope: ScopeConfig::default(),
            tracked_only: false,
        }
    }
}

/// [`analyze_project_with`] using the default split threshold.
pub fn analyze_project(root: &Path, deep: bool, with_rtk: bool) -> Result<ProjectAnalysis> {
    analyze_project_with(
        root,
        &AnalyzeOptions {
            deep,
            with_rtk,
            split_threshold_tokens: DEFAULT_SPLIT_THRESHOLD_TOKENS,
            scope: ScopeConfig::default(),
            tracked_only: false,
        },
    )
}

pub fn analyze_project_with(root: &Path, opts: &AnalyzeOptions) -> Result<ProjectAnalysis> {
    analyze_project_with_cache(root, opts, None)
}

/// [`analyze_project_with`] backed by the persistent metrics cache in `metrics_cache_dir`
/// (normally `StoragePaths::cache_dir`; `None` keeps the cache in memory only). The cache
/// file lives at `<metrics_cache_dir>/<project_hash>/metrics_v1.json`, outside the project;
/// failing to write it never fails the analysis.
pub fn analyze_project_with_cache(
    root: &Path,
    opts: &AnalyzeOptions,
    metrics_cache_dir: Option<&Path>,
) -> Result<ProjectAnalysis> {
    let AnalyzeOptions {
        deep,
        with_rtk,
        split_threshold_tokens,
        scope,
        tracked_only,
    } = opts.clone();
    let canonical = fs::canonicalize(root)
        .with_context(|| format!("Не удалось получить канонический путь для {:?}", root))?;
    let scope_filter = if tracked_only {
        ScopeFilter::build_git_scoped(&canonical, &scope)?
    } else {
        ScopeFilter::build(&canonical, &scope)?
    };
    let file_cache = match metrics_cache_dir {
        Some(dir) => {
            AnalyzedFileCache::with_disk(&canonical, DiskMetricsCache::load(dir, &canonical))
        }
        None => AnalyzedFileCache::new(&canonical),
    };
    let ctx = Ctx {
        root: &canonical,
        scope: &scope_filter,
        cache: &file_cache,
    };

    let (project_type, detected_name, workspace_members) =
        detect_type_and_name(&canonical, &scope_filter);
    let name_source = if detected_name.is_some() {
        NameSource::Declared
    } else {
        NameSource::Fallback
    };
    let name = detected_name.unwrap_or_else(|| fallback_project_name(&canonical));
    let description = extract_description(&canonical, &scope_filter, &name);
    let commands = detect_commands(&canonical, &scope_filter, &project_type, with_rtk);
    let root_entrypoints = detect_root_entrypoints(&canonical, &scope_filter);
    let mut detected_modules = discover_subsystems(
        &ctx,
        &workspace_members,
        &project_type,
        deep,
        with_rtk,
        split_threshold_tokens,
    );
    // Metadata projects (`.mdo`): configuration subsystems replace the directory modules
    // whose files they fully cover (D8).
    let mdo_modules = mdo::discover_mdo_subsystems(&canonical, scope_filter.files());
    if !mdo_modules.is_empty() {
        let key_covered: BTreeSet<&str> = mdo_modules
            .iter()
            .flat_map(|m| m.key_files.iter().map(String::as_str))
            .collect();
        let covered: BTreeSet<&str> = mdo_modules
            .iter()
            .flat_map(|m| m.files.iter().map(|f| f.path.as_str()))
            .collect();
        // Both must hold: covered key files decide which directory ids are replaced, and
        // covering every file means no file is lost with the replaced module.
        detected_modules.retain(|m| {
            m.files.is_empty()
                || !m.key_files.iter().all(|k| key_covered.contains(k.as_str()))
                || !m.files.iter().all(|f| covered.contains(f.path.as_str()))
        });
        detected_modules.extend(mdo_modules);
        detected_modules.sort_by(|a, b| a.dir_path.cmp(&b.dir_path).then_with(|| a.id.cmp(&b.id)));
    }
    let rules = generate_default_rules(&project_type, with_rtk);
    // Best effort: an unwritable cache dir only costs the next run its warm start.
    let _ = file_cache.save();
    file_cache.release_contents();
    let detected_token_map = file_cache.token_map();

    Ok(ProjectAnalysis {
        detected_token_map,
        file_cache: Some(Arc::new(file_cache)),
        name,
        name_source,
        skipped_untracked: scope_filter.skipped_untracked().to_vec(),
        root_dir: canonical,
        project_type,
        description,
        detected_modules,
        root_entrypoints,
        commands,
        workspace_members,
        rules,
    })
}

/// Re-detects the single top-level module at `rel_dir` (project-relative) without discovering
/// the rest of the project: same file selection, split check, symbols and test command as
/// [`analyze_project_with_cache`] for that directory. `child_dirs` are the project-relative
/// directories of the other top-level modules nested in `rel_dir`; `known_files` are the
/// module's files as last recorded.
///
/// Returns `Ok(None)` whenever a full detection is required instead: the project holds `.mdo`
/// metadata (cross-directory subsystems), `rel_dir` is `src` or a monorepo parent directory
/// (modules by layout), `rel_dir` is not an inspectable directory in scope,
/// a build manifest outside `known_files` appeared in a subdirectory (a new nested module),
/// or the module now crosses the split threshold. The returned analysis carries the project
/// metadata and exactly this module in `detected_modules`.
pub fn analyze_module_in_place(
    root: &Path,
    opts: &AnalyzeOptions,
    rel_dir: &str,
    child_dirs: &[String],
    known_files: &[String],
    metrics_cache_dir: Option<&Path>,
) -> Result<Option<ProjectAnalysis>> {
    let canonical = fs::canonicalize(root)
        .with_context(|| format!("Не удалось получить канонический путь для {:?}", root))?;
    let rel_dir = rel_dir.trim_matches('/');
    let dir = canonical.join(rel_dir);
    // `src` and the monorepo parents are modules by layout, not by manifest: a new file or
    // subdirectory can turn them into several modules, which only a full detection sees.
    if rel_dir.is_empty()
        || rel_dir == "."
        || rel_dir == "src"
        || MONOREPO_PARENT_DIRS.contains(&rel_dir)
        || !dir.is_dir()
        || is_ignored_path(&dir, &canonical)
    {
        return Ok(None);
    }
    let scope_filter = if opts.tracked_only {
        ScopeFilter::build_git_scoped(&canonical, &opts.scope)?
    } else {
        ScopeFilter::build(&canonical, &opts.scope)?
    };
    if !scope_filter.allows_dir(&dir)
        || scope_filter.files().iter().any(|f| {
            Path::new(f)
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("mdo"))
        })
    {
        return Ok(None);
    }
    let children: Vec<String> = child_dirs
        .iter()
        .map(|c| format!("{}/", c.trim_matches('/')))
        .collect();
    let new_manifest = scope_filter
        .files_under(rel_dir)
        .iter()
        .filter(|f| !children.iter().any(|c| f.starts_with(c.as_str())))
        .filter(|f| !known_files.iter().any(|k| k == *f))
        .any(|f| {
            let rest = &f[rel_dir.len() + 1..];
            rest.contains('/')
                && rest
                    .rsplit('/')
                    .next()
                    .is_some_and(|name| MODULE_MANIFESTS.contains(&name))
        });
    if new_manifest {
        return Ok(None);
    }

    let file_cache = match metrics_cache_dir {
        Some(cache_dir) => {
            AnalyzedFileCache::with_disk(&canonical, DiskMetricsCache::load(cache_dir, &canonical))
        }
        None => AnalyzedFileCache::new(&canonical),
    };
    let ctx = Ctx {
        root: &canonical,
        scope: &scope_filter,
        cache: &file_cache,
    };
    let (project_type, detected_name, workspace_members) =
        detect_type_and_name(&canonical, &scope_filter);
    let name_source = if detected_name.is_some() {
        NameSource::Declared
    } else {
        NameSource::Fallback
    };
    let name = detected_name.unwrap_or_else(|| fallback_project_name(&canonical));
    let child_paths: Vec<PathBuf> = child_dirs
        .iter()
        .map(|c| canonical.join(c.trim_matches('/')))
        .collect();
    let knobs = DirKnobs {
        pt: &project_type,
        deep: opts.deep,
        with_rtk: opts.with_rtk,
        split_threshold: opts.split_threshold_tokens,
    };
    let DirModules::Single(module) = inspect_dir(&ctx, &dir, &child_paths, &[], &knobs) else {
        return Ok(None);
    };
    let _ = file_cache.save();
    file_cache.release_contents();
    Ok(Some(ProjectAnalysis {
        detected_token_map: file_cache.token_map(),
        file_cache: Some(Arc::new(file_cache)),
        description: extract_description(&canonical, &scope_filter, &name),
        commands: detect_commands(&canonical, &scope_filter, &project_type, opts.with_rtk),
        root_entrypoints: detect_root_entrypoints(&canonical, &scope_filter),
        rules: generate_default_rules(&project_type, opts.with_rtk),
        name,
        name_source,
        skipped_untracked: scope_filter.skipped_untracked().to_vec(),
        root_dir: canonical,
        project_type,
        detected_modules: vec![module],
        workspace_members,
    }))
}

/// Project name used when no manifest declares one: the main checkout's directory name for a
/// linked git worktree (parent of `git rev-parse --git-common-dir`), otherwise `root`'s own name.
pub(crate) fn fallback_project_name(root: &Path) -> String {
    crate::git::main_checkout_dir_name(root)
        .or_else(|| {
            root.file_name()
                .and_then(|n| n.to_str())
                .map(str::to_string)
        })
        .unwrap_or_else(|| "my-project".to_string())
}

fn detect_type_and_name(
    root: &Path,
    scope: &ScopeFilter,
) -> (ProjectType, Option<String>, Vec<String>) {
    // 1. Rust
    if scope.exists(&root.join("Cargo.toml")) {
        let (name, ws_members) = parse_cargo_toml(&root.join("Cargo.toml"));
        return (ProjectType::Rust, name, ws_members);
    }

    // 2. Gradle (Kotlin/Java) - check before package.json so KMP / Android projects classify correctly
    if let Some((ptype, name, ws_members)) = parse_gradle(root, scope) {
        return (ptype, name, ws_members);
    }

    // 3. Maven (Java)
    if let Some((ptype, name, ws_members)) = parse_maven(root, scope) {
        return (ptype, name, ws_members);
    }

    // 4. BSL platform (BSL/MDO)
    if let Some((ptype, name, ws_members)) = parse_one_c(root, scope) {
        return (ptype, name, ws_members);
    }

    // 5. TypeScript / JavaScript
    if scope.exists(&root.join("package.json")) || scope.exists(&root.join("pnpm-workspace.yaml")) {
        let (name, mut ws_members) = parse_package_json(&root.join("package.json"));
        let pnpm_ws = parse_pnpm_workspace_yaml(&root.join("pnpm-workspace.yaml"));
        for w in pnpm_ws {
            if !ws_members.contains(&w) {
                ws_members.push(w);
            }
        }
        return (ProjectType::TypeScript, name, ws_members);
    }

    // 6. Python
    if scope.exists(&root.join("pyproject.toml"))
        || scope.exists(&root.join("requirements.txt"))
        || scope.exists(&root.join("Pipfile"))
    {
        let name = parse_pyproject_name(&root.join("pyproject.toml"));
        return (ProjectType::Python, name, Vec::new());
    }

    // 7. Go
    if scope.exists(&root.join("go.mod")) {
        let name = parse_go_mod_name(&root.join("go.mod"));
        return (ProjectType::Go, name, Vec::new());
    }

    // 8. DevOps / IaC
    if scope.exists(&root.join("docker-compose.yml"))
        || scope.exists(&root.join("compose.yaml"))
        || scope.exists(&root.join("Dockerfile"))
        || scope.exists(&root.join("ansible.cfg"))
    {
        return (ProjectType::DevOps, None, Vec::new());
    }

    (ProjectType::Generic, None, Vec::new())
}

fn parse_gradle(
    root: &Path,
    scope: &ScopeFilter,
) -> Option<(ProjectType, Option<String>, Vec<String>)> {
    let settings_kts = root.join("settings.gradle.kts");
    let settings = root.join("settings.gradle");
    let build_kts = root.join("build.gradle.kts");
    let build = root.join("build.gradle");

    if !scope.exists(&settings_kts)
        && !scope.exists(&settings)
        && !scope.exists(&build_kts)
        && !scope.exists(&build)
    {
        return None;
    }

    let (name, members) = gradle::parse_gradle_workspace(root);

    let is_kotlin = scope.exists(&settings_kts) || scope.exists(&build_kts) || {
        let b = scope.read_to_string(&build).unwrap_or_default();
        b.contains("kotlin")
    };

    let ptype = if is_kotlin {
        ProjectType::Kotlin
    } else {
        ProjectType::Java
    };

    Some((ptype, name, members))
}

fn parse_maven(
    root: &Path,
    scope: &ScopeFilter,
) -> Option<(ProjectType, Option<String>, Vec<String>)> {
    let pom = root.join("pom.xml");
    if !scope.exists(&pom) {
        return None;
    }
    let name = scope.read_to_string(&pom).ok().and_then(|content| {
        let extract = |tag: &str| -> Option<String> {
            let open = format!("<{tag}>");
            let close = format!("</{tag}>");
            let start = content.find(&open)? + open.len();
            let end = content[start..].find(&close)? + start;
            Some(content[start..end].trim().to_string())
        };
        extract("artifactId").or_else(|| extract("name"))
    });
    Some((ProjectType::Java, name, Vec::new()))
}

fn parse_one_c(
    root: &Path,
    scope: &ScopeFilter,
) -> Option<(ProjectType, Option<String>, Vec<String>)> {
    if scope.exists(&root.join("Configuration.xml"))
        || scope.exists(&root.join("src/cf"))
        || scope.exists(&root.join("src/Configuration"))
        || scope.exists(&root.join("ibcmd.inf"))
        || scope.exists(&root.join("packagedef"))
    {
        Some((ProjectType::OneC, None, Vec::new()))
    } else {
        None
    }
}

fn parse_cargo_toml(path: &Path) -> (Option<String>, Vec<String>) {
    let content = match fs::read_to_string(path) {
        Ok(c) => c,
        Err(_) => return (None, Vec::new()),
    };

    if let Ok(parsed) = content.parse::<toml::Value>() {
        let pkg_name = parsed
            .get("package")
            .and_then(|p| p.get("name"))
            .and_then(|n| n.as_str())
            .map(|s| s.to_string());
        let ws_members = parsed
            .get("workspace")
            .and_then(|w| w.get("members"))
            .and_then(|m| m.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        return (pkg_name, ws_members);
    }

    let mut pkg_name = None;
    let mut ws_members = Vec::new();
    let mut in_workspace_members = false;
    let mut in_package_section = false;

    for line in content.lines() {
        let line_no_comment = line.split('#').next().unwrap_or(line);
        let trimmed = line_no_comment.trim();

        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_package_section = trimmed == "[package]";
        }

        if trimmed.starts_with("members = [") || trimmed == "members = [" {
            in_workspace_members = true;
            // inline members
            if let Some(start) = trimmed.find('[') {
                if let Some(end) = trimmed.rfind(']') {
                    let slice = &trimmed[start + 1..end];
                    for item in slice.split(',') {
                        let m = item.trim().trim_matches('"').trim_matches('\'');
                        if !m.is_empty() {
                            ws_members.push(m.to_string());
                        }
                    }
                    in_workspace_members = false;
                }
            }
            continue;
        }

        if in_workspace_members {
            if trimmed.starts_with(']') {
                in_workspace_members = false;
            } else {
                let m = trimmed
                    .trim_end_matches(',')
                    .trim_matches('"')
                    .trim_matches('\'');
                if !m.is_empty() {
                    ws_members.push(m.to_string());
                }
            }
            continue;
        }

        if in_package_section
            && pkg_name.is_none()
            && (trimmed.starts_with("name =") || trimmed.starts_with("name="))
        {
            let parts: Vec<&str> = trimmed.split('=').collect();
            if parts.len() >= 2 {
                pkg_name = Some(
                    parts[1]
                        .trim()
                        .trim_matches('"')
                        .trim_matches('\'')
                        .to_string(),
                );
            }
        }
    }

    (pkg_name, ws_members)
}

fn parse_package_json(path: &Path) -> (Option<String>, Vec<String>) {
    let content = match fs::read_to_string(path) {
        Ok(c) => c,
        Err(_) => return (None, Vec::new()),
    };

    let parsed: serde_json::Value = match serde_json::from_str(&content) {
        Ok(v) => v,
        Err(_) => return (None, Vec::new()),
    };

    let name = parsed
        .get("name")
        .and_then(|n| n.as_str())
        .map(|s| s.to_string());
    let mut ws = Vec::new();

    if let Some(workspaces) = parsed.get("workspaces") {
        if let Some(arr) = workspaces.as_array() {
            for v in arr {
                if let Some(s) = v.as_str() {
                    ws.push(s.to_string());
                }
            }
        } else if let Some(packages) = workspaces.get("packages").and_then(|p| p.as_array()) {
            for v in packages {
                if let Some(s) = v.as_str() {
                    ws.push(s.to_string());
                }
            }
        }
    }

    (name, ws)
}

fn parse_pnpm_workspace_yaml(path: &Path) -> Vec<String> {
    let content = match fs::read_to_string(path) {
        Ok(c) => c,
        Err(_) => return Vec::new(),
    };

    let mut members = Vec::new();
    let mut in_packages = false;

    for line in content.lines() {
        // Убираем комментарии перед парсингом
        let line_no_comment = if let Some(idx) = line.find('#') {
            &line[..idx]
        } else {
            line
        };
        let trimmed = line_no_comment.trim();

        if trimmed.starts_with("packages:") {
            in_packages = true;
            continue;
        }

        if in_packages {
            if trimmed.is_empty() {
                continue;
            }

            // Если не пустая строка и нет отступа — выход из секции packages
            if !line.starts_with(' ') && !line.starts_with('\t') {
                in_packages = false;
                continue;
            }

            if trimmed.starts_with('-') {
                let item = trimmed
                    .trim_start_matches('-')
                    .trim()
                    .trim_matches('\'')
                    .trim_matches('"')
                    .trim();
                // Игнорируем пустые элементы и отрицающие глобы вида '!**/test/**'
                if !item.is_empty() && !item.starts_with('!') {
                    members.push(item.to_string());
                }
            }
        }
    }

    members
}

fn parse_pyproject_name(path: &Path) -> Option<String> {
    let content = fs::read_to_string(path).ok()?;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("name =") || trimmed.starts_with("name=") {
            let parts: Vec<&str> = trimmed.split('=').collect();
            if parts.len() >= 2 {
                return Some(
                    parts[1]
                        .trim()
                        .trim_matches('"')
                        .trim_matches('\'')
                        .to_string(),
                );
            }
        }
    }
    None
}

fn parse_go_mod_name(path: &Path) -> Option<String> {
    let content = fs::read_to_string(path).ok()?;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("module ") {
            let parts: Vec<&str> = trimmed.split_whitespace().collect();
            if parts.len() >= 2 {
                let mod_path = parts[1];
                let short_name = mod_path.split('/').next_back().unwrap_or(mod_path);
                return Some(short_name.to_string());
            }
        }
    }
    None
}

fn extract_description(root: &Path, scope: &ScopeFilter, fallback_name: &str) -> String {
    for readme_name in &["README.md", "readme.md", "README.txt"] {
        let readme_path = root.join(readme_name);
        if let Ok(content) = scope.read_to_string(&readme_path) {
            let mut in_comment = false;
            for line in content.lines() {
                let trimmed = line.trim();
                if in_comment {
                    if trimmed.contains("-->") {
                        in_comment = false;
                    }
                    continue;
                }
                if trimmed.starts_with("<!--") {
                    if !trimmed.contains("-->") {
                        in_comment = true;
                    }
                    continue;
                }
                if !trimmed.is_empty()
                    && !trimmed.starts_with('#')
                    && !trimmed.starts_with("![")
                    && !trimmed.starts_with("[![")
                    && !trimmed.starts_with('[')
                    && !trimmed.starts_with('<')
                    && !trimmed.starts_with("---")
                    && !trimmed.starts_with("```")
                    && trimmed.len() > 15
                {
                    return crate::openviking::truncate_to_boundary(trimmed, 220);
                }
            }
        }
    }
    format!("Проект {}", fallback_name)
}

pub fn prefix_with_rtk(cmd: &str) -> String {
    let trimmed = cmd.trim();
    if trimmed.is_empty() || trimmed.starts_with("rtk ") {
        trimmed.to_string()
    } else {
        format!("rtk {}", trimmed)
    }
}

pub use crate::tokens::count_tokens;

fn detect_commands(
    root: &Path,
    scope: &ScopeFilter,
    pt: &ProjectType,
    with_rtk: bool,
) -> ProjectCommands {
    let mut cmds = ProjectCommands::default();

    match pt {
        ProjectType::Rust => {
            cmds.build = Some("cargo build".to_string());
            cmds.test = Some("cargo test".to_string());
            cmds.lint = Some("cargo clippy".to_string());
            cmds.fmt = Some("cargo fmt --check".to_string());
            if scope.exists(&root.join("src/main.rs")) {
                cmds.run = Some("cargo run".to_string());
            }
        }
        ProjectType::TypeScript => {
            let pm = if scope.exists(&root.join("pnpm-lock.yaml")) {
                "pnpm"
            } else if scope.exists(&root.join("bun.lockb")) || scope.exists(&root.join("bun.lock"))
            {
                "bun"
            } else if scope.exists(&root.join("yarn.lock")) {
                "yarn"
            } else {
                "npm"
            };

            let pkg_path = root.join("package.json");
            if let Ok(content) = scope.read_to_string(&pkg_path) {
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(&content) {
                    if let Some(scripts) = val.get("scripts").and_then(|s| s.as_object()) {
                        for (k, v) in scripts {
                            if let Some(cmd_str) = v.as_str() {
                                cmds.custom.insert(k.clone(), cmd_str.to_string());
                            }
                        }

                        if scripts.contains_key("build") {
                            cmds.build = Some(format!("{} run build", pm));
                        }
                        if scripts.contains_key("test") {
                            cmds.test = Some(format!("{} test", pm));
                        }
                        if scripts.contains_key("lint") {
                            cmds.lint = Some(format!("{} run lint", pm));
                        }
                        if scripts.contains_key("format") || scripts.contains_key("fmt") {
                            cmds.fmt = Some(format!("{} run format", pm));
                        }
                        if scripts.contains_key("dev") {
                            cmds.run = Some(format!("{} run dev", pm));
                        } else if scripts.contains_key("start") {
                            cmds.run = Some(format!("{} start", pm));
                        }
                    }
                }
            }

            if cmds.build.is_none() {
                cmds.build = Some(format!("{} run build", pm));
            }
            if cmds.test.is_none() {
                cmds.test = Some(format!("{} test", pm));
            }
        }
        ProjectType::Python => {
            let is_uv = scope.exists(&root.join("uv.lock"))
                || scope
                    .read_to_string(&root.join("pyproject.toml"))
                    .map(|c| c.contains("[tool.uv]"))
                    .unwrap_or(false);
            let is_poetry = scope.exists(&root.join("poetry.lock"));

            if is_uv {
                cmds.build = Some("uv build".to_string());
                cmds.test = Some("uv run pytest".to_string());
                cmds.lint = Some("uv run ruff check".to_string());
                cmds.fmt = Some("uv run ruff format --check".to_string());
                cmds.run = Some("uv run python main.py".to_string());
            } else if is_poetry {
                cmds.build = Some("poetry build".to_string());
                cmds.test = Some("poetry run pytest".to_string());
                cmds.lint = Some("poetry run flake8".to_string());
                cmds.fmt = Some("poetry run black --check .".to_string());
            } else {
                cmds.test = Some("pytest".to_string());
                cmds.lint = Some("ruff check || flake8".to_string());
                cmds.fmt = Some("ruff format --check || black --check .".to_string());
            }
        }
        ProjectType::Go => {
            cmds.build = Some("go build ./...".to_string());
            cmds.test = Some("go test -v ./...".to_string());
            cmds.lint = Some("golangci-lint run".to_string());
            cmds.fmt = Some("gofmt -l .".to_string());
            cmds.run = Some("go run .".to_string());
        }
        ProjectType::DevOps => {
            if scope.exists(&root.join("compose.yaml"))
                || scope.exists(&root.join("docker-compose.yml"))
            {
                cmds.run = Some("docker compose up -d".to_string());
                cmds.test = Some("docker compose config".to_string());
            }
        }
        ProjectType::Kotlin | ProjectType::Java => {
            let gradlew = root.join("gradlew");
            let cmd_prefix = if scope.exists(&gradlew) {
                "./gradlew"
            } else if scope.exists(&root.join("pom.xml")) {
                "mvn"
            } else {
                "gradle"
            };
            if cmd_prefix == "mvn" {
                cmds.build = Some("mvn compile".to_string());
                cmds.test = Some("mvn test".to_string());
                cmds.run = Some("mvn exec:java".to_string());
            } else {
                cmds.build = Some(format!("{cmd_prefix} build"));
                cmds.test = Some(format!("{cmd_prefix} test"));
                cmds.run = Some(format!("{cmd_prefix} run"));
            }
        }
        ProjectType::OneC => {
            cmds.build = Some("ibcmd infobase update".to_string());
            cmds.test = Some("vrunner runtest".to_string());
        }
        ProjectType::Generic => {
            if scope.exists(&root.join("Makefile")) {
                cmds.build = Some("make build".to_string());
                cmds.test = Some("make test".to_string());
                cmds.lint = Some("make lint".to_string());
            }
        }
    }

    if let Some(mise_tasks) = mise::parse_mise_tasks(root, scope) {
        if let Some(build) = mise_tasks.build {
            cmds.build = Some(build);
        }
        if let Some(test) = mise_tasks.test {
            cmds.test = Some(test);
        }
        if let Some(lint) = mise_tasks.lint {
            cmds.lint = Some(lint);
        }
        if let Some(fmt) = mise_tasks.fmt {
            cmds.fmt = Some(fmt);
        }
        if let Some(run) = mise_tasks.run {
            cmds.run = Some(run);
        }
        for (k, v) in mise_tasks.custom {
            cmds.custom.insert(k, v);
        }
    }

    if with_rtk {
        cmds.build = cmds.build.map(|c| prefix_with_rtk(&c));
        cmds.test = cmds.test.map(|c| prefix_with_rtk(&c));
        cmds.lint = cmds.lint.map(|c| prefix_with_rtk(&c));
        cmds.fmt = cmds.fmt.map(|c| prefix_with_rtk(&c));
        cmds.run = cmds.run.map(|c| prefix_with_rtk(&c));
        for val in cmds.custom.values_mut() {
            *val = prefix_with_rtk(val);
        }
    }

    cmds
}

fn detect_root_entrypoints(root: &Path, scope: &ScopeFilter) -> Vec<String> {
    let candidate_paths = &[
        "src/main.rs",
        "src/lib.rs",
        "src/index.ts",
        "src/main.ts",
        "src/app.ts",
        "index.ts",
        "index.js",
        "main.py",
        "app.py",
        "src/main.py",
        "main.go",
        "Cargo.toml",
        "package.json",
        "pyproject.toml",
        "go.mod",
        "Dockerfile",
        "compose.yaml",
        "docker-compose.yml",
        "mise.toml",
        "build.gradle.kts",
        "settings.gradle.kts",
        "build.gradle",
        "settings.gradle",
        "pom.xml",
        "CMakeLists.txt",
        "Makefile",
        "pnpm-workspace.yaml",
        "Justfile",
        "justfile",
    ];

    let mut entrypoints = Vec::new();
    for p in candidate_paths {
        if scope.exists(&root.join(p)) {
            entrypoints.push(p.to_string());
        }
    }

    // Сканируем src/bin/*.rs если есть
    let bin_dir = root.join("src").join("bin");
    // Sorted (`read_dir` order is not stable between machines).
    for entry in scope.read_dir(&bin_dir) {
        let name = entry
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if name.ends_with(".rs") {
            entrypoints.push(format!("src/bin/{}", name));
        }
    }

    entrypoints
}

pub fn is_ignored_path(path: &Path, root: &Path) -> bool {
    let rel = path.strip_prefix(root).unwrap_or(path);
    rel.components().any(|comp| {
        let s = comp.as_os_str().to_string_lossy();
        IGNORED_DIRS.contains(&s.as_ref())
    })
}

fn discover_subsystems(
    ctx: &Ctx,
    workspace_members: &[String],
    pt: &ProjectType,
    deep: bool,
    with_rtk: bool,
    split_threshold: usize,
) -> Vec<DiscoveredModule> {
    let root = ctx.root;
    let mut dirs_to_inspect: Vec<PathBuf> = Vec::new();

    // 1. Проверяем explicit workspace members (crates/*, packages/*, apps/*, etc.)
    for member in workspace_members {
        let trimmed_member = member.trim().trim_start_matches("./").trim_end_matches('/');
        if trimmed_member.is_empty() || trimmed_member == "." {
            continue;
        }
        if trimmed_member.ends_with("/*") || trimmed_member.ends_with("/**") {
            let base_dir = trimmed_member
                .trim_end_matches("/*")
                .trim_end_matches("/**");
            let full_base = root.join(base_dir);
            if !is_ignored_path(&full_base, root) && ctx.scope.is_dir(&full_base) {
                for path in ctx.scope.read_dir(&full_base) {
                    if ctx.scope.is_dir(&path) {
                        let name = file_name_of(&path);
                        if !IGNORED_DIRS.contains(&name.as_str())
                            && !is_ignored_path(&path, root)
                            && !dirs_to_inspect.contains(&path)
                        {
                            dirs_to_inspect.push(path);
                        }
                    }
                }
            }
        } else {
            let full = root.join(trimmed_member);
            if ctx.scope.is_dir(&full)
                && !is_ignored_path(&full, root)
                && !dirs_to_inspect.contains(&full)
            {
                dirs_to_inspect.push(full);
            }
        }
    }

    // 2. Стандартные папки монорепозиториев и сервисов
    for common_parent in MONOREPO_PARENT_DIRS {
        let parent_dir = root.join(common_parent);
        if ctx.scope.is_dir(&parent_dir) {
            let mut has_subdirs = false;
            let mut has_direct_files = false;
            {
                for path in ctx.scope.read_dir(&parent_dir) {
                    if ctx.scope.is_dir(&path) {
                        let name = file_name_of(&path);
                        if !name.starts_with('.')
                            && !IGNORED_DIRS.contains(&name.as_str())
                            && !is_ignored_path(&path, root)
                            && contains_relevant_files(ctx, &path)
                        {
                            has_subdirs = true;
                            if !dirs_to_inspect.contains(&path) {
                                dirs_to_inspect.push(path);
                            }
                        }
                    } else if ctx.scope.is_file(&path) {
                        let name = file_name_of(&path);
                        if !name.starts_with('.')
                            && !is_ignored_filename(&name)
                            && !is_ignored_path(&path, root)
                        {
                            has_direct_files = true;
                        }
                    }
                }
            }
            if (has_direct_files || (!has_subdirs && contains_relevant_files(ctx, &parent_dir)))
                && !dirs_to_inspect.contains(&parent_dir)
            {
                dirs_to_inspect.push(parent_dir);
            }
        }
    }

    // 3. Подпапки в src/ (например, src/api, src/db, src/services)
    let src_dir = root.join("src");
    let mut has_src_subdirs = false;
    if ctx.scope.is_dir(&src_dir) {
        for path in ctx.scope.read_dir(&src_dir) {
            if ctx.scope.is_dir(&path) {
                let name = file_name_of(&path);
                if !IGNORED_DIRS.contains(&name.as_str()) && !dirs_to_inspect.contains(&path) {
                    dirs_to_inspect.push(path);
                    has_src_subdirs = true;
                }
            }
        }
    }

    // Files placed directly in `src/` next to its subdirectories belong to `src` itself;
    // the subdirectories are excluded from it as inspected on their own.
    let add_root_src = has_src_subdirs
        && !dirs_to_inspect.contains(&src_dir)
        && ctx.scope.read_dir(&src_dir).into_iter().any(|path| {
            ctx.scope.is_file(&path)
                && subsystem_extension(ctx, &path, &file_name_of(&path))
                    .is_some_and(|ext| SOURCE_CODE_EXTENSIONS.contains(&ext.as_str()))
        });
    if add_root_src {
        dirs_to_inspect.push(src_dir.clone());
    }

    // 4. Если в src/ нет поддиректорий, но есть несколько файлов
    let mut flat_src_modules: Vec<DiscoveredModule> = Vec::new();
    if !has_src_subdirs && ctx.scope.is_dir(&src_dir) {
        {
            let mut code_files = Vec::new();
            for path in ctx.scope.read_dir(&src_dir) {
                if ctx.scope.is_file(&path) {
                    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
                    if CODE_EXTENSIONS.contains(&ext) && ctx.scope.allows_file(&path) {
                        code_files.push(path);
                    }
                }
            }
            code_files.sort();

            if code_files.len() > 2 {
                let mut seen_symbols: HashMap<String, BTreeSet<String>> = HashMap::new();
                for file_path in code_files {
                    let stem = file_path
                        .file_stem()
                        .map(|s| s.to_string_lossy().to_string())
                        .unwrap_or_else(|| "module".to_string());
                    let mod_id = if stem == "main" || stem == "lib" {
                        "core".to_string()
                    } else {
                        stem.clone()
                    };
                    let target_dir_path = format!("src/{}", mod_id);
                    let rel = ctx.rel(&file_path);
                    let is_ep = is_file_entrypoint(&format!(
                        "{}.{}",
                        stem,
                        file_path.extension().and_then(|e| e.to_str()).unwrap_or("")
                    ));
                    let lines = ctx.cache.lines(&rel);
                    let symbols = ctx.cache.symbols(&rel, deep);
                    let seen = seen_symbols.entry(target_dir_path.clone()).or_default();
                    let sub_file = SubsystemFile {
                        path: rel.clone(),
                        is_entrypoint: is_ep,
                        lines,
                    };

                    if let Some(existing) = flat_src_modules
                        .iter_mut()
                        .find(|m| m.dir_path == target_dir_path)
                    {
                        existing.name = mod_id;
                        existing.key_files.push(sub_file.path.clone());
                        existing.files.push(sub_file);
                        if is_ep && !existing.entrypoints.contains(&rel) {
                            existing.entrypoints.push(rel);
                        }
                        for sym in symbols {
                            if seen.insert(sym.clone()) {
                                existing.symbols.push(sym);
                            }
                        }
                    } else {
                        seen.extend(symbols.iter().cloned());
                        flat_src_modules.push(DiscoveredModule {
                            id: sanitize_id(&target_dir_path),
                            parent: None,
                            dir_path: target_dir_path,
                            name: stem,
                            key_files: vec![sub_file.path.clone()],
                            files: vec![sub_file],
                            entrypoints: if is_ep { vec![rel] } else { Vec::new() },
                            symbols,
                            test_cmd: None,
                        });
                    }
                }
            } else if !dirs_to_inspect.contains(&src_dir) {
                dirs_to_inspect.push(src_dir.clone());
            }
        }
    }

    // 5. Директории верхнего уровня (scripts, infra, docs, tests, etc.)
    {
        for path in ctx.scope.read_dir(root) {
            if ctx.scope.is_dir(&path) {
                let name = file_name_of(&path);
                if !IGNORED_DIRS.contains(&name.as_str())
                    && name != "src"
                    && name != "crates"
                    && name != "packages"
                    && name != "apps"
                    && name != "services"
                    && name != "modules"
                    && !dirs_to_inspect.contains(&path)
                    && !dirs_to_inspect
                        .iter()
                        .any(|d| d.starts_with(&path) && d != &path)
                {
                    // Проверяем, есть ли там хотя бы один полезный файл с кодом/конфигом
                    if contains_relevant_files(ctx, &path) {
                        dirs_to_inspect.push(path);
                    }
                }
            }
        }
    }

    // Сортировка по пути
    dirs_to_inspect.sort();

    let mut result = Vec::new();
    // Modules of the added root `src`: they yield their ids to all other modules.
    let mut root_src_modules = Vec::new();
    for dir in &dirs_to_inspect {
        if is_ignored_path(dir, root) || !ctx.scope.allows_dir(dir) {
            continue;
        }
        let child_inspected_dirs: Vec<PathBuf> = dirs_to_inspect
            .iter()
            .filter(|other| other != &dir && other.starts_with(dir))
            .cloned()
            .collect();
        let knobs = DirKnobs {
            pt,
            deep,
            with_rtk,
            split_threshold,
        };
        let is_root_src = add_root_src && *dir == src_dir;
        // Only the added root `src` keeps its inspected subdirectories out of a split.
        let split_excluded: &[PathBuf] = if is_root_src {
            &child_inspected_dirs
        } else {
            &[]
        };
        let target = if is_root_src {
            &mut root_src_modules
        } else {
            &mut result
        };
        match inspect_dir(ctx, dir, &child_inspected_dirs, split_excluded, &knobs) {
            DirModules::Empty => {}
            DirModules::Single(m) => target.push(m),
            DirModules::Split(ms) => target.extend(ms),
        }
    }

    result.extend(flat_src_modules);

    // Disambiguate duplicate IDs from colliding dir paths (e.g. a/b_c vs a_b/c)
    let mut id_counts: HashMap<String, usize> = HashMap::new();
    for m in &result {
        *id_counts.entry(m.id.clone()).or_default() += 1;
    }
    for m in &mut result {
        if id_counts.get(&m.id).copied().unwrap_or(0) > 1 {
            m.id = crate::analysis::generator::disambiguate_id(&m.id, &m.dir_path);
        }
    }
    yield_taken_ids(&mut root_src_modules, &id_counts);
    result.extend(root_src_modules);
    result.sort_by(|a, b| a.dir_path.cmp(&b.dir_path));

    result
}

/// Disambiguates the ids of `added` modules that are `taken` by other modules or repeat
/// among themselves, so adding them never renames a module that existed without them.
fn yield_taken_ids(added: &mut [DiscoveredModule], taken: &HashMap<String, usize>) {
    let mut own: HashMap<String, usize> = HashMap::new();
    for m in added.iter() {
        *own.entry(m.id.clone()).or_default() += 1;
    }
    let mut renamed_src = None;
    for m in added.iter_mut() {
        if taken.contains_key(&m.id) || own[&m.id] > 1 {
            m.id = crate::analysis::generator::disambiguate_id(&m.id, &m.dir_path);
            if m.dir_path == "src" {
                renamed_src = Some(m.id.clone());
            }
        }
    }
    // The split-off modules follow a renamed `src`.
    if let Some(id) = renamed_src {
        for m in added.iter_mut() {
            if m.parent.as_deref() == Some("src") {
                m.parent = Some(id.clone());
            }
        }
    }
}

/// Detection settings shared by every inspected directory.
struct DirKnobs<'a> {
    pt: &'a ProjectType,
    deep: bool,
    with_rtk: bool,
    split_threshold: usize,
}

/// Modules produced by one inspected directory.
enum DirModules {
    /// No subsystem file in the directory.
    Empty,
    /// One module (the directory stays below the split threshold).
    Single(DiscoveredModule),
    /// The directory was split into a parent and per-module subsystems.
    Split(Vec<DiscoveredModule>),
}

/// Builds the module(s) of one top-level inspected `dir` (absolute), skipping the subtrees of
/// `child_inspected_dirs` (inspected on their own). A split skips the top-level directories
/// in `split_excluded`.
fn inspect_dir(
    ctx: &Ctx,
    dir: &Path,
    child_inspected_dirs: &[PathBuf],
    split_excluded: &[PathBuf],
    knobs: &DirKnobs,
) -> DirModules {
    let DirKnobs {
        pt,
        deep,
        with_rtk,
        split_threshold,
    } = *knobs;
    let rel_path = ctx.rel(dir);
    let module_name = dir
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| rel_path.clone());

    let mut all_files = Vec::new();
    collect_files_recursive_excluding(ctx, dir, &mut all_files, 0, 12, child_inspected_dirs);
    if all_files.is_empty() {
        return DirModules::Empty;
    }

    let test_cmd = match pt {
        ProjectType::Rust => {
            if ctx.scope.exists(&dir.join("Cargo.toml")) {
                let pkg_name = parse_cargo_toml(&dir.join("Cargo.toml"))
                    .0
                    .unwrap_or_else(|| module_name.clone());
                let cmd = format!("cargo test -p {}", pkg_name);
                Some(if with_rtk { prefix_with_rtk(&cmd) } else { cmd })
            } else {
                None
            }
        }
        ProjectType::TypeScript => {
            if ctx.scope.exists(&dir.join("package.json")) {
                let cmd = format!("pnpm --filter {} test", module_name);
                Some(if with_rtk { prefix_with_rtk(&cmd) } else { cmd })
            } else {
                None
            }
        }
        _ => None,
    };

    let id = sanitize_id(&rel_path);
    let counts = (split_threshold > 0)
        .then(|| tokens_if_over(ctx, &all_files, split_threshold))
        .flatten();
    if let Some(counts) = counts {
        let entries = module_entries(ctx, dir, 0, true, &counts, split_excluded);
        let split = SplitContext {
            ctx,
            counts: &counts,
            threshold: split_threshold,
            deep,
            test_cmd: &test_cmd,
        };
        let mut out = Vec::new();
        split.split(dir, &id, &module_name, None, entries, &mut out);
        return DirModules::Split(out);
    }

    let ModuleContents {
        files,
        key_files,
        entrypoints,
        symbols,
    } = module_contents(ctx, dir, all_files, deep);

    DirModules::Single(DiscoveredModule {
        id,
        parent: None,
        dir_path: rel_path,
        name: module_name,
        files,
        key_files,
        entrypoints,
        symbols,
        test_cmd,
    })
}

/// The file-derived fields of a [`DiscoveredModule`].
struct ModuleContents {
    files: Vec<SubsystemFile>,
    key_files: Vec<String>,
    entrypoints: Vec<String>,
    symbols: Vec<String>,
}

/// Orders all `files` of a module (entrypoints first, then by path) and takes its key files,
/// entrypoints and symbols (resolved from `dir`) from the representative ones.
fn module_contents(
    ctx: &Ctx,
    dir: &Path,
    mut files: Vec<SubsystemFile>,
    deep: bool,
) -> ModuleContents {
    sort_entrypoints_first(&mut files);
    let representative = representative_files(&files);
    ModuleContents {
        key_files: representative.iter().map(|f| f.path.clone()).collect(),
        entrypoints: representative
            .iter()
            .filter(|f| f.is_entrypoint)
            .map(|f| f.path.clone())
            .collect(),
        symbols: extract_symbols_from_files(ctx, dir, &representative, deep),
        files,
    }
}

fn contains_relevant_files(ctx: &Ctx, dir: &Path) -> bool {
    contains_relevant_files_depth(ctx, dir, 0, 8)
}

/// Whether a code or markdown file in scope lies under `dir` (at `current_depth`) within
/// `max_depth` levels, skipping dot- and ignored directories. Answered from the sorted
/// scope index instead of walking the file system.
fn contains_relevant_files_depth(
    ctx: &Ctx,
    dir: &Path,
    current_depth: usize,
    max_depth: usize,
) -> bool {
    if current_depth >= max_depth {
        return false;
    }
    let rel_dir = ctx.rel(dir);
    let prefix_len = if rel_dir.is_empty() {
        0
    } else {
        rel_dir.len() + 1
    };
    ctx.scope.files_under(&rel_dir).iter().any(|file| {
        let rest = &file[prefix_len..];
        let mut segments: Vec<&str> = rest.split('/').collect();
        let Some(name) = segments.pop() else {
            return false;
        };
        if current_depth + segments.len() >= max_depth
            || segments
                .iter()
                .any(|d| d.starts_with('.') || IGNORED_DIRS.contains(d))
            || is_ignored_filename(name)
        {
            return false;
        }
        Path::new(name)
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .is_some_and(|ext| CODE_EXTENSIONS.contains(&ext.as_str()) || ext == "md")
    })
}

/// Number of representative files a module details in its card.
pub(crate) const MAX_KEY_FILES: usize = 15;

fn sort_entrypoints_first(files: &mut [SubsystemFile]) {
    files.sort_by(|a, b| {
        b.is_entrypoint
            .cmp(&a.is_entrypoint)
            .then_with(|| a.path.cmp(&b.path))
    });
}

/// The [`MAX_KEY_FILES`] most representative files (entrypoints first, then larger, then by
/// path), ordered entrypoints first, then by path, so a file growing past another does not
/// reorder the output.
fn representative_files(files: &[SubsystemFile]) -> Vec<SubsystemFile> {
    let mut files = files.to_vec();
    files.sort_by(|a, b| {
        b.is_entrypoint
            .cmp(&a.is_entrypoint)
            .then_with(|| b.lines.cmp(&a.lines))
            .then_with(|| a.path.cmp(&b.path))
    });
    files.truncate(MAX_KEY_FILES);
    sort_entrypoints_first(&mut files);
    files
}

/// BPE token counts by relative path, so a split tokenizes each file once.
type TokenCounts = HashMap<String, usize>;

/// Token counts of `files` (relative to `root`) when their BPE size is above `threshold`.
/// Skips tokenizing when the byte size already fits: a token spans at least one byte.
fn tokens_if_over(ctx: &Ctx, files: &[SubsystemFile], threshold: usize) -> Option<TokenCounts> {
    let bytes: u64 = files
        .iter()
        .filter_map(|f| fs::metadata(ctx.root.join(&f.path)).ok())
        .map(|m| m.len())
        .sum();
    if bytes <= threshold as u64 {
        return None;
    }

    // Fast heuristic pre-check to avoid tiktoken BPE initialization on cold start
    let fast_estimated_tokens: usize = files.iter().map(|f| ctx.cache.fast_tokens(&f.path)).sum();

    if fast_estimated_tokens <= threshold {
        return None;
    }

    let workers = std::thread::available_parallelism().map_or(1, |n| n.get());
    let chunk = files.len().div_ceil(workers).max(1);
    let cache = ctx.cache;
    let counts: TokenCounts = std::thread::scope(|scope| {
        let handles: Vec<_> = files
            .chunks(chunk)
            .map(|part| scope.spawn(move || tokenize_files(cache, part)))
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap_or_default())
            .collect()
    });
    (counts.values().sum::<usize>() > threshold).then_some(counts)
}

/// BPE tokens of `files` (`0` for binaries), shared through the run's metrics cache.
fn tokenize_files(cache: &AnalyzedFileCache, files: &[SubsystemFile]) -> Vec<(String, usize)> {
    files
        .iter()
        .map(|f| (f.path.clone(), cache.bpe_tokens(&f.path)))
        .collect()
}

fn files_tokens(counts: &TokenCounts, files: &[SubsystemFile]) -> usize {
    files
        .iter()
        .map(|f| counts.get(&f.path).copied().unwrap_or(0))
        .sum()
}

/// A top-level piece of a module considered for splitting: every file and directory
/// sharing one stem (`foo.rs` + `foo/` form a single Rust module).
#[derive(Debug)]
struct ModuleEntry {
    stem: String,
    /// The directory of the entry, when it has one.
    dir: Option<PathBuf>,
    /// Depth of `dir` below the module root.
    dir_depth: usize,
    /// The single file of a file-only entry.
    file: Option<PathBuf>,
    files: Vec<SubsystemFile>,
    tokens: usize,
    /// Module entrypoints (`lib.rs`, `mod.rs`, `Cargo.toml`, …) never leave their module.
    pinned: bool,
}

/// Top-level entries of `dir`, grouped by stem and sorted by it. For a module `top`
/// directory with `src/`, the entries of `src/` replace `src` itself, so a crate splits
/// along its source modules while `Cargo.toml`, `tests/`, etc. stay alongside.
///
/// `depth` is the depth of `dir` below the module root, matching the limit of
/// `collect_files_recursive`, so a split covers the same files as the whole module.
/// Directories in `excluded` are left out: they are inspected on their own.
fn module_entries(
    ctx: &Ctx,
    dir: &Path,
    depth: usize,
    top: bool,
    counts: &TokenCounts,
    excluded: &[PathBuf],
) -> Vec<ModuleEntry> {
    let src = dir.join("src");
    let mut sources: Vec<(PathBuf, usize)> = vec![(dir.to_path_buf(), depth + 1)];
    if top && ctx.scope.is_dir(&src) && !excluded.contains(&src) {
        sources.push((src.clone(), depth + 2));
    }

    let mut by_stem: BTreeMap<String, ModuleEntry> = BTreeMap::new();
    for (parent, depth) in sources {
        for path in ctx.scope.read_dir(&parent) {
            if path == src && top {
                continue;
            }
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let mut files = Vec::new();
            let is_dir = ctx.scope.is_dir(&path);
            if is_dir {
                if IGNORED_DIRS.contains(&name.as_str())
                    || !ctx.scope.allows_dir(&path)
                    || excluded.contains(&path)
                {
                    continue;
                }
                collect_files_recursive(ctx, &path, &mut files, depth, 12);
            } else if ctx.scope.is_file(&path) {
                files.extend(subsystem_file(ctx, &ctx.rel(&path), &name));
            }
            if files.is_empty() {
                continue;
            }
            let in_test_dir = dir
                .file_name()
                .map(|n| n == "tests" || n == "test")
                .unwrap_or(false);

            let is_all_tests = !in_test_dir
                && !files.is_empty()
                && files
                    .iter()
                    .all(|f| tests_classifier::is_test_path(&f.path));

            let stem = if is_all_tests {
                tests_classifier::test_group_stem(&files[0].path)
            } else if is_dir {
                name.clone()
            } else {
                path.file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| name.clone())
            };
            let tokens = files_tokens(counts, &files);
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_lowercase();
            let is_source = SOURCE_CODE_EXTENSIONS.contains(&ext.as_str());
            let pinned = !is_all_tests && !is_dir && (is_file_entrypoint(&name) || !is_source);
            let entry = by_stem.entry(stem.clone()).or_insert_with(|| ModuleEntry {
                stem,
                dir: None,
                dir_depth: depth,
                file: None,
                files: Vec::new(),
                tokens: 0,
                pinned: false,
            });
            if is_dir {
                if entry.dir.is_none() {
                    entry.dir = Some(path.clone());
                }
            } else if entry.file.is_none() {
                entry.file = Some(path.clone());
            }
            entry.files.extend(files);
            entry.tokens += tokens;
            entry.pinned |= pinned;
        }
    }
    by_stem.into_values().collect()
}

/// Standard monorepo/service parent directories: their subdirectories are modules, and the
/// parent itself becomes one only while it has direct files or no subdirectories.
const MONOREPO_PARENT_DIRS: &[&str] = &[
    "crates",
    "packages",
    "apps",
    "services",
    "modules",
    "plugins",
    "internal",
    "cmd",
    "pkg",
    "libs",
    "infra",
    "submodules",
];

/// Build manifests that make a directory a module of its own.
const MODULE_MANIFESTS: &[&str] = &[
    "Cargo.toml",
    "package.json",
    "pyproject.toml",
    "go.mod",
    "build.gradle",
    "build.gradle.kts",
    "pom.xml",
    "CMakeLists.txt",
];

/// File name of `path` as a string (empty for paths without one).
fn file_name_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default()
}

fn is_flat_file_collection(scope: &ScopeFilter, dir: &Path) -> bool {
    for m in MODULE_MANIFESTS {
        if scope.is_file(&dir.join(m)) {
            return false;
        }
    }
    if scope.is_dir(&dir.join("src")) {
        return false;
    }
    if scope.is_file(&dir.with_extension("rs")) {
        return false;
    }

    {
        for path in scope.read_dir(dir) {
            if scope.is_file(&path) {
                let name = file_name_of(&path).to_ascii_lowercase();
                if name == "lib.rs"
                    || name == "mod.rs"
                    || name == "__init__.py"
                    || name.starts_with("main.")
                    || name.starts_with("index.")
                    || name.starts_with("app.")
                    || name.starts_with("server.")
                {
                    return false;
                }
            }
        }
    }
    true
}

/// Splits an oversized module into subsystems that each fit `threshold` tokens.
struct SplitContext<'a> {
    ctx: &'a Ctx<'a>,
    counts: &'a TokenCounts,
    threshold: usize,
    deep: bool,
    test_cmd: &'a Option<String>,
}

impl SplitContext<'_> {
    /// Keeps `entries` in the module `id` until it fits, promoting the largest unpinned
    /// entries (ties by stem) to child modules `<id>_<stem>`; children still over the
    /// threshold are split the same way. A lone oversized file cannot shrink further.
    fn split(
        &self,
        dir: &Path,
        id: &str,
        name: &str,
        parent: Option<&str>,
        entries: Vec<ModuleEntry>,
        out: &mut Vec<DiscoveredModule>,
    ) {
        let is_pure_doc_dir = (id == "docs" || id == "reports" || id == "references")
            && entries.iter().all(|e| {
                !e.files.iter().any(|f| {
                    let ext = Path::new(&f.path)
                        .extension()
                        .and_then(|e| e.to_str())
                        .unwrap_or("");
                    SOURCE_CODE_EXTENSIONS.contains(&ext)
                })
            });
        if is_pure_doc_dir {
            let all_files = entries.into_iter().flat_map(|e| e.files).collect();
            out.push(self.module(dir, dir, id, name, parent, all_files));
            return;
        }

        let is_flat = is_flat_file_collection(self.ctx.scope, dir);
        let mut order: Vec<usize> = (0..entries.len()).filter(|&i| !entries[i].pinned).collect();
        order.sort_by(|&a, &b| {
            entries[b]
                .tokens
                .cmp(&entries[a].tokens)
                .then_with(|| entries[a].stem.cmp(&entries[b].stem))
        });
        let mut kept_tokens: usize = entries.iter().map(|e| e.tokens).sum();
        let mut promoted = vec![false; entries.len()];
        for i in order {
            if kept_tokens <= self.threshold {
                break;
            }
            let entry = &entries[i];
            if entry.dir.is_none() && (entry.tokens < MIN_SINGLE_FILE_SUBSYSTEM_TOKENS || is_flat) {
                continue;
            }
            // Invariant: never promote a single test file into an L1 subsystem on any level (including tests/ dir)
            let is_single_test_file = entry.dir.is_none()
                && entry.stem != "tests"
                && !entry.stem.starts_with("tests_")
                && entry
                    .files
                    .iter()
                    .any(|f| tests_classifier::is_test_path(&f.path));
            if is_single_test_file {
                continue;
            }
            promoted[i] = true;
            kept_tokens -= entries[i].tokens;
        }

        let mut kept_files = Vec::new();
        let mut children = Vec::new();
        for (entry, is_promoted) in entries.into_iter().zip(promoted) {
            if is_promoted {
                children.push(entry);
            } else {
                kept_files.extend(entry.files);
            }
        }
        if !kept_files.is_empty() {
            out.push(self.module(dir, dir, id, name, parent, kept_files));
        }

        for child in children {
            let child_id = sanitize_id(&format!("{id}_{}", child.stem));
            let child_name = format!("{name} {}", child.stem);
            let is_test_group = child.stem == "tests"
                || child.stem.starts_with("tests_")
                || child
                    .files
                    .iter()
                    .all(|f| tests_classifier::is_test_path(&f.path));
            if is_test_group {
                let target_path = child
                    .dir
                    .as_deref()
                    .or(child.file.as_deref())
                    .unwrap_or(dir);
                out.push(self.module(
                    target_path,
                    dir,
                    &child_id,
                    &child_name,
                    Some(id),
                    child.files,
                ));
                continue;
            }
            match (&child.dir, child.tokens > self.threshold) {
                (Some(child_dir), true) => {
                    let mut child_entries = module_entries(
                        self.ctx,
                        child_dir,
                        child.dir_depth,
                        false,
                        self.counts,
                        &[],
                    );
                    if let Some(file) = &child.file {
                        // `foo.rs` declares the `foo/` module: it stays with its children.
                        let rel = self.ctx.rel(file);
                        let files: Vec<SubsystemFile> = child
                            .files
                            .iter()
                            .filter(|f| f.path == rel)
                            .cloned()
                            .collect();
                        child_entries.push(ModuleEntry {
                            stem: String::new(),
                            dir: None,
                            dir_depth: child.dir_depth,
                            file: Some(file.clone()),
                            tokens: files_tokens(self.counts, &files),
                            files,
                            pinned: true,
                        });
                    }
                    self.split(
                        child_dir,
                        &child_id,
                        &child_name,
                        Some(id),
                        child_entries,
                        out,
                    );
                }
                (Some(child_dir), false) => {
                    out.push(self.module(
                        child_dir,
                        child_dir,
                        &child_id,
                        &child_name,
                        Some(id),
                        child.files,
                    ));
                }
                (None, _) => {
                    let file = child.file.as_deref().unwrap_or(dir);
                    out.push(self.module(file, dir, &child_id, &child_name, Some(id), child.files));
                }
            }
        }
    }

    /// Builds a module rooted at `path` (directory or file) whose symbols resolve from `dir`.
    fn module(
        &self,
        path: &Path,
        dir: &Path,
        id: &str,
        name: &str,
        parent: Option<&str>,
        files: Vec<SubsystemFile>,
    ) -> DiscoveredModule {
        let ModuleContents {
            files,
            key_files,
            entrypoints,
            symbols,
        } = module_contents(self.ctx, dir, files, self.deep);
        DiscoveredModule {
            id: id.to_string(),
            parent: parent.map(str::to_string),
            dir_path: self.ctx.rel(path),
            name: name.to_string(),
            files,
            key_files,
            entrypoints,
            symbols,
            test_cmd: self.test_cmd.clone(),
        }
    }
}

/// Subsystem files under `current` (at `depth`, descending to `max_depth`), skipping
/// [`IGNORED_DIRS`] and the subtrees of `excluded_dirs`. Selected from the sorted scope
/// index, so the file system is not walked again.
fn collect_files_recursive_excluding(
    ctx: &Ctx,
    current: &Path,
    acc: &mut Vec<SubsystemFile>,
    depth: usize,
    max_depth: usize,
    excluded_dirs: &[PathBuf],
) {
    if depth > max_depth {
        return;
    }
    let rel_dir = ctx.rel(current);
    let prefix_len = if rel_dir.is_empty() {
        0
    } else {
        rel_dir.len() + 1
    };
    let excluded: Vec<String> = excluded_dirs
        .iter()
        .map(|ex| format!("{}/", ctx.rel(ex)))
        .collect();
    for file in ctx.scope.files_under(&rel_dir) {
        let mut segments: Vec<&str> = file[prefix_len..].split('/').collect();
        let Some(name) = segments.pop() else {
            continue;
        };
        if depth + segments.len() > max_depth
            || segments.iter().any(|d| IGNORED_DIRS.contains(d))
            || excluded.iter().any(|ex| file.starts_with(ex.as_str()))
        {
            continue;
        }
        acc.extend(subsystem_file(ctx, file, name));
    }
}

fn collect_files_recursive(
    ctx: &Ctx,
    current: &Path,
    acc: &mut Vec<SubsystemFile>,
    depth: usize,
    max_depth: usize,
) {
    collect_files_recursive_excluding(ctx, current, acc, depth, max_depth, &[]);
}

/// Lowercased extension of a file that may enter a subsystem: in scope and not an ignored
/// name. `None` otherwise.
fn subsystem_extension(ctx: &Ctx, path: &Path, name: &str) -> Option<String> {
    if is_ignored_filename(name) || !ctx.scope.allows_file(path) {
        return None;
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    Some(ext.to_lowercase())
}

/// A code or markdown file in scope (project-relative `rel`, named `name`) as a subsystem
/// file; `None` for other files.
fn subsystem_file(ctx: &Ctx, rel: &str, name: &str) -> Option<SubsystemFile> {
    let ext = subsystem_extension(ctx, Path::new(rel), name)?;
    if !(CODE_EXTENSIONS.contains(&ext.as_str()) || ext == "md") {
        return None;
    }
    Some(SubsystemFile {
        path: rel.to_string(),
        is_entrypoint: is_file_entrypoint(name),
        lines: ctx.cache.lines(rel),
    })
}

fn is_file_entrypoint(name: &str) -> bool {
    matches!(
        name,
        "main.rs"
            | "lib.rs"
            | "mod.rs"
            | "index.ts"
            | "index.tsx"
            | "index.js"
            | "main.ts"
            | "app.ts"
            | "server.ts"
            | "main.py"
            | "app.py"
            | "__init__.py"
            | "main.go"
            | "Cargo.toml"
            | "package.json"
            | "build.gradle.kts"
            | "build.gradle"
            | "pom.xml"
            | "CMakeLists.txt"
    )
}

pub use tests_classifier::is_test_path;

fn extract_symbols_from_files(
    ctx: &Ctx,
    subsystem_dir: &Path,
    files: &[SubsystemFile],
    deep: bool,
) -> Vec<String> {
    let mut symbols = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let max_files = if deep {
        files.len().min(15)
    } else {
        files.len().min(5)
    };
    let max_symbols = if deep { 30 } else { 10 };

    for f in files
        .iter()
        .filter(|f| !is_test_path(&f.path))
        .take(max_files)
    {
        let full_path = subsystem_dir.join(
            Path::new(&f.path)
                .file_name()
                .unwrap_or_else(|| std::ffi::OsStr::new("")),
        );
        // A same-named file directly in the subsystem dir wins (historical resolution);
        // otherwise `f.path` is already project-relative.
        let target_rel = if ctx.scope.exists(&full_path) {
            ctx.rel(&full_path)
        } else {
            f.path.clone()
        };

        for s in ctx.cache.symbols(&target_rel, deep) {
            if seen.insert(s.clone()) {
                symbols.push(s);
            }
            if symbols.len() >= max_symbols {
                break;
            }
        }

        if symbols.len() >= max_symbols {
            break;
        }
    }

    symbols
}

/// Symbols of a file at `path` (any form: only its extension matters) with `content`.
/// Memoized per file by [`AnalyzedFileCache`].
pub(crate) fn compute_symbols(path: &str, content: &str, deep: bool) -> Vec<String> {
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    if ext == "rs" {
        let syms = extract_rust_symbols(content, deep);
        if !syms.is_empty() {
            return syms;
        }
    }
    if let Some(adapter) = crate::analysis::lang::adapter_for_ext(&ext) {
        let syms = adapter.extract_symbols(content);
        if !syms.is_empty() {
            return syms;
        }
    }
    extract_multiline_symbols(content, &ext, deep)
}

/// Every public symbol of a file, with the fallbacks of [`compute_symbols`] and no limits.
/// The result does not depend on line endings.
pub(crate) fn all_public_symbols(path: &str, content: &str) -> Vec<String> {
    let content = content.replace("\r\n", "\n");
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    if let Some(adapter) = crate::analysis::lang::adapter_for_ext(&ext) {
        let syms = adapter.extract_all_symbols(&content, &ext);
        if !syms.is_empty() {
            return syms;
        }
    }
    extract_multiline_symbols_within(&content, &ext, usize::MAX, usize::MAX)
}

pub fn extract_rust_symbols(content: &str, deep: bool) -> Vec<String> {
    extract_rust_symbols_within(content, deep, if deep { 30 } else { 10 })
}

/// Public items of Rust `content`, with `members` (trait and impl methods) on request;
/// stops after the item that reaches `max_symbols`.
pub(crate) fn extract_rust_symbols_within(
    content: &str,
    members: bool,
    max_symbols: usize,
) -> Vec<String> {
    let mut symbols = Vec::new();
    let file = match syn::parse_file(content) {
        Ok(f) => f,
        Err(_) => return Vec::new(),
    };

    for item in file.items {
        if item_attrs(&item).is_some_and(has_cfg_test) {
            continue;
        }
        match item {
            syn::Item::Fn(f) => {
                if is_syn_pub(&f.vis) {
                    let vis = &f.vis;
                    let sig = &f.sig;
                    let full = quote::quote!(#vis #sig).to_string();
                    let cleaned = normalize_signature_whitespace(&full);
                    if let Some(sanitized) = sanitize_symbol(&cleaned) {
                        if !symbols.contains(&sanitized) {
                            symbols.push(sanitized);
                        }
                    }
                }
            }
            syn::Item::Struct(s) => {
                if is_syn_pub(&s.vis) {
                    let vis = &s.vis;
                    let ident = &s.ident;
                    let generics = &s.generics;
                    let full = quote::quote!(#vis struct #ident #generics).to_string();
                    let cleaned = normalize_signature_whitespace(&full);
                    if let Some(sanitized) = sanitize_symbol(&cleaned) {
                        if !symbols.contains(&sanitized) {
                            symbols.push(sanitized);
                        }
                    }
                }
            }
            syn::Item::Enum(e) => {
                if is_syn_pub(&e.vis) {
                    let vis = &e.vis;
                    let ident = &e.ident;
                    let generics = &e.generics;
                    let full = quote::quote!(#vis enum #ident #generics).to_string();
                    let cleaned = normalize_signature_whitespace(&full);
                    if let Some(sanitized) = sanitize_symbol(&cleaned) {
                        if !symbols.contains(&sanitized) {
                            symbols.push(sanitized);
                        }
                    }
                }
            }
            syn::Item::Trait(t) => {
                if is_syn_pub(&t.vis) {
                    let vis = &t.vis;
                    let ident = &t.ident;
                    let generics = &t.generics;
                    let full = quote::quote!(#vis trait #ident #generics).to_string();
                    let cleaned = normalize_signature_whitespace(&full);
                    if let Some(sanitized) = sanitize_symbol(&cleaned) {
                        if !symbols.contains(&sanitized) {
                            symbols.push(sanitized);
                        }
                    }
                    if members {
                        for trait_item in &t.items {
                            if let syn::TraitItem::Fn(trait_fn) = trait_item {
                                let sig = &trait_fn.sig;
                                let full = quote::quote!(#sig).to_string();
                                let cleaned =
                                    format!("    {}", normalize_signature_whitespace(&full));
                                if let Some(sanitized) = sanitize_symbol(&cleaned) {
                                    if !symbols.contains(&sanitized) {
                                        symbols.push(sanitized);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            syn::Item::Type(t) => {
                if is_syn_pub(&t.vis) {
                    let vis = &t.vis;
                    let ident = &t.ident;
                    let generics = &t.generics;
                    let ty = &t.ty;
                    let full = quote::quote!(#vis type #ident #generics = #ty).to_string();
                    let cleaned = normalize_signature_whitespace(&full);
                    if let Some(sanitized) = sanitize_symbol(&cleaned) {
                        if !symbols.contains(&sanitized) {
                            symbols.push(sanitized);
                        }
                    }
                }
            }
            syn::Item::Const(c) => {
                if is_syn_pub(&c.vis) {
                    let vis = &c.vis;
                    let ident = &c.ident;
                    let ty = &c.ty;
                    let expr = &c.expr;
                    let full = quote::quote!(#vis const #ident: #ty = #expr).to_string();
                    let cleaned = normalize_signature_whitespace(&full);
                    if let Some(sanitized) = sanitize_symbol(&cleaned) {
                        if !symbols.contains(&sanitized) {
                            symbols.push(sanitized);
                        }
                    }
                }
            }
            syn::Item::Impl(imp) if members => {
                for item in &imp.items {
                    if let syn::ImplItem::Fn(method) = item {
                        if is_syn_pub(&method.vis) {
                            let vis = &method.vis;
                            let sig = &method.sig;
                            let full = quote::quote!(#vis #sig).to_string();
                            let cleaned = normalize_signature_whitespace(&full);
                            if let Some(sanitized) = sanitize_symbol(&cleaned) {
                                if !symbols.contains(&sanitized) {
                                    symbols.push(sanitized);
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }

        if symbols.len() >= max_symbols {
            break;
        }
    }

    symbols
}

fn item_attrs(item: &syn::Item) -> Option<&[syn::Attribute]> {
    Some(match item {
        syn::Item::Fn(i) => &i.attrs,
        syn::Item::Struct(i) => &i.attrs,
        syn::Item::Enum(i) => &i.attrs,
        syn::Item::Trait(i) => &i.attrs,
        syn::Item::Type(i) => &i.attrs,
        syn::Item::Const(i) => &i.attrs,
        syn::Item::Impl(i) => &i.attrs,
        syn::Item::Mod(i) => &i.attrs,
        _ => return None,
    })
}

/// `#[cfg(test)]`, or `#[cfg(all(test, ..))]` where `test` is a direct operand.
pub(crate) fn has_cfg_test(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|a| {
        if !a.path().is_ident("cfg") {
            return false;
        }
        let Ok(meta) = a.parse_args::<syn::Meta>() else {
            return false;
        };
        match meta {
            syn::Meta::Path(p) => p.is_ident("test"),
            syn::Meta::List(l) if l.path.is_ident("all") => l
                .parse_args_with(
                    syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated,
                )
                .is_ok_and(|ops| {
                    ops.iter()
                        .any(|m| matches!(m, syn::Meta::Path(p) if p.is_ident("test")))
                }),
            _ => false,
        }
    })
}

pub(crate) fn is_syn_pub(vis: &syn::Visibility) -> bool {
    matches!(
        vis,
        syn::Visibility::Public(_) | syn::Visibility::Restricted(_)
    )
}

fn normalize_signature_whitespace(s: &str) -> String {
    let mut clean = s
        .replace(" < ", "<")
        .replace("< ", "<")
        .replace(" >", ">")
        .replace(" > ", "> ")
        .replace(" ( ", "(")
        .replace("( ", "(")
        .replace(" )", ")")
        .replace(" : ", ": ")
        .replace(" ;", ";")
        .replace(" , ", ", ")
        .replace(" ,", ", ")
        .replace("& mut ", "&mut ")
        .replace(" & mut ", " &mut ")
        .replace("& '", "&'")
        .replace(" & '", " &'")
        .replace("( &", "(&")
        .replace("(& ", "(&")
        .replace("& ", "&")
        .replace(" & ", " &");

    clean = clean.replace("(& ", "(&");
    clean = clean.replace("( &", "(&");

    let words: Vec<&str> = clean.split_whitespace().collect();
    let joined = words.join(" ");
    joined
        .replace(" (", "(")
        .replace(":(", ": (")
        .replace("->(", "-> (")
        .replace("+(", "+ (")
}

pub fn extract_multiline_symbols(content: &str, ext: &str, deep: bool) -> Vec<String> {
    let max_lines = if deep { usize::MAX } else { 200 };
    let max_symbols = if deep { 30 } else { 10 };
    extract_multiline_symbols_within(content, ext, max_lines, max_symbols)
}

/// Public signatures in the first `max_lines` lines of `content`, at most `max_symbols`.
pub(crate) fn extract_multiline_symbols_within(
    content: &str,
    ext: &str,
    max_lines: usize,
    max_symbols: usize,
) -> Vec<String> {
    let mut symbols = Vec::new();

    let lines: Vec<&str> = content.lines().take(max_lines).collect();
    let mut idx = 0;

    while idx < lines.len() {
        let trimmed = lines[idx].trim();

        if is_symbol_start(trimmed, ext) {
            let mut accumulated = String::new();
            let mut parens: i32 = 0;
            let mut brackets: i32 = 0;
            let mut line_count = 0;

            while idx < lines.len() && line_count < 12 {
                let current_line = lines[idx].trim();
                if !accumulated.is_empty() {
                    accumulated.push(' ');
                }
                accumulated.push_str(current_line);

                for ch in current_line.chars() {
                    match ch {
                        '(' => parens += 1,
                        ')' => parens = (parens - 1).max(0),
                        '[' => brackets += 1,
                        ']' => brackets = (brackets - 1).max(0),
                        _ => {}
                    }
                }

                line_count += 1;
                idx += 1;

                if ext == "py" {
                    if parens == 0 && brackets == 0 && current_line.ends_with(':') {
                        break;
                    }
                } else if parens == 0
                    && brackets == 0
                    && (current_line.contains('{') || current_line.ends_with(';'))
                {
                    break;
                }
            }

            let cleaned = clean_multiline_signature(&accumulated, ext);
            if !cleaned.is_empty() {
                if let Some(sanitized) = sanitize_symbol(&cleaned) {
                    if !symbols.contains(&sanitized) {
                        symbols.push(sanitized);
                    }
                }
            }

            if symbols.len() >= max_symbols {
                break;
            }
        } else {
            idx += 1;
        }
    }

    symbols
}

fn is_symbol_start(line: &str, ext: &str) -> bool {
    match ext {
        "ts" | "tsx" | "js" | "jsx" => {
            line.starts_with("export async function ")
                || line.starts_with("export function ")
                || line.starts_with("export class ")
                || line.starts_with("export abstract class ")
                || line.starts_with("export interface ")
                || line.starts_with("export type ")
                || line.starts_with("export enum ")
                || line.starts_with("export const ")
        }
        "py" => {
            (line.starts_with("def ")
                || line.starts_with("async def ")
                || line.starts_with("class "))
                && !line.starts_with("def _")
                && !line.starts_with("async def _")
        }
        "go" => {
            (line.starts_with("func ") || line.starts_with("type "))
                && line
                    .chars()
                    .nth(5)
                    .map(|c| c.is_uppercase())
                    .unwrap_or(false)
        }
        "rs" => {
            line.starts_with("pub struct ")
                || line.starts_with("pub enum ")
                || line.starts_with("pub trait ")
                || line.starts_with("pub fn ")
                || line.starts_with("pub async fn ")
                || line.starts_with("pub type ")
                || line.starts_with("pub const ")
        }
        _ => {
            line.starts_with("pub ")
                || line.starts_with("export ")
                || line.starts_with("public ")
                || line.starts_with("class ")
                || line.starts_with("def ")
                || line.starts_with("func ")
        }
    }
}

fn find_param_parens(s: &str) -> Option<(usize, usize)> {
    let start_search = if s.starts_with("func (") {
        // Go method receiver: skip receiver (recv Type)
        let mut depth = 0;
        let mut recv_end = 0;
        for (i, ch) in s.char_indices() {
            if ch == '(' {
                depth += 1;
            } else if ch == ')' {
                depth -= 1;
                if depth == 0 {
                    recv_end = i + 1;
                    break;
                }
            }
        }
        recv_end
    } else {
        0
    };

    let open_idx = s[start_search..].find('(').map(|i| start_search + i)?;
    let mut depth = 0;
    for (i, ch) in s[open_idx..].char_indices() {
        if ch == '(' {
            depth += 1;
        } else if ch == ')' {
            depth -= 1;
            if depth == 0 {
                return Some((open_idx, open_idx + i));
            }
        }
    }
    None
}

pub(crate) fn clean_multiline_signature(raw: &str, ext: &str) -> String {
    let mut sig = raw.trim();
    if ext == "py" {
        sig = sig.trim_end_matches(':').trim();
    } else {
        if let Some(pos) = sig.find('{') {
            sig = &sig[..pos];
        }
        sig = sig.trim_end_matches(';').trim();
    }
    let words: Vec<&str> = sig.split_whitespace().collect();
    let joined = words.join(" ");
    if joined.len() > 280 {
        if let Some((open_idx, close_idx)) = find_param_parens(&joined) {
            let truncated = format!(
                "{}(...){}",
                joined[..open_idx].trim_end(),
                &joined[close_idx + 1..]
            );
            if truncated.len() > 280 {
                let mut end = 277;
                while !truncated.is_char_boundary(end) {
                    end -= 1;
                }
                format!("{}...", &truncated[..end])
            } else {
                truncated
            }
        } else {
            let mut end = 277;
            while !joined.is_char_boundary(end) {
                end -= 1;
            }
            format!("{}...", &joined[..end])
        }
    } else {
        joined
    }
}

#[allow(dead_code)]
pub fn clean_symbol_line(line: &str) -> String {
    let without_brace = line.split('{').next().unwrap_or(line).trim();
    let without_semicolon = without_brace.trim_end_matches(';').trim();
    if without_semicolon.len() > 120 {
        format!("{}...", &without_semicolon[..117])
    } else {
        without_semicolon.to_string()
    }
}

pub fn sanitize_symbol(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if is_private_key(trimmed) {
        return None;
    }
    let redacted_assign = redact_sensitive_assignment(trimmed);
    let fully_redacted = redact_secret_patterns(&redacted_assign);
    Some(fully_redacted)
}

fn is_private_key(s: &str) -> bool {
    let lower = s.to_lowercase();
    lower.contains("-----begin")
        || lower.contains("private key")
        || lower.contains("ssh-rsa")
        || lower.contains("ssh-ed25519")
        || lower.contains("pgp private")
}

fn redact_sensitive_assignment(s: &str) -> String {
    if let Some(eq_idx) = s.find('=') {
        let left = &s[..eq_idx];
        let right = s[eq_idx + 1..].trim();
        let upper_left = left.to_uppercase();

        let sensitive_words = &[
            "API_KEY",
            "SECRET",
            "TOKEN",
            "PASSWORD",
            "PASSWD",
            "AUTH",
            "CREDENTIAL",
            "PRIVATE_KEY",
            "ACCESS_KEY",
        ];

        let has_sensitive_word = sensitive_words.iter().any(|&w| upper_left.contains(w));
        let is_quoted = right.starts_with('"') || right.starts_with('\'');

        if has_sensitive_word && is_quoted {
            let left_trimmed = left.trim_end();
            return format!("{} = \"[REDACTED]\"", left_trimmed);
        }
    }
    s.to_string()
}

fn redact_secret_patterns(s: &str) -> String {
    let mut result = s.to_string();

    let prefixes = &[
        "sk-", "ghp_", "gho_", "ghu_", "ghs_", "ghr_", "AKIA", "AIza", "eyJh",
    ];
    for &prefix in prefixes {
        while let Some(start_idx) = result.find(prefix) {
            let after = &result[start_idx..];
            let token_len = after
                .find(|c: char| {
                    c.is_whitespace()
                        || c == '"'
                        || c == '\''
                        || c == ';'
                        || c == ','
                        || c == ')'
                        || c == '}'
                        || c == ']'
                })
                .unwrap_or(after.len());

            if token_len >= prefix.len() + 6 {
                result.replace_range(start_idx..start_idx + token_len, "[REDACTED]");
            } else {
                break;
            }
        }
    }

    let lower = result.to_lowercase();
    if let Some(bearer_idx) = lower.find("bearer ") {
        let after_bearer = &result[bearer_idx + 7..];
        let token_len = after_bearer
            .find(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == ';' || c == ',')
            .unwrap_or(after_bearer.len());
        if token_len > 4 {
            result.replace_range(bearer_idx + 7..bearer_idx + 7 + token_len, "[REDACTED]");
        }
    }

    result
}

fn generate_default_rules(pt: &ProjectType, with_rtk: bool) -> Vec<String> {
    match pt {
        ProjectType::Rust => {
            let clippy = if with_rtk {
                "rtk cargo clippy --all-targets"
            } else {
                "cargo clippy --all-targets"
            };
            let fmt = if with_rtk {
                "rtk cargo fmt --check"
            } else {
                "cargo fmt --check"
            };
            vec![
                "Все внешние крейты и зависимости строго объявляются в Cargo.toml.".to_string(),
                format!("Код должен проходить `{}` и `{}` без ошибок.", clippy, fmt),
                "Использование `unsafe` запрещено без исчерпывающего комментария безопасности `// SAFETY:`.".to_string(),
                "Публичные структуры и функции должны сопровождаться docstring (`///`).".to_string(),
            ]
        }
        ProjectType::TypeScript => {
            let fmt_lint = if with_rtk {
                "rtk biome / rtk prettier"
            } else {
                "biome / prettier"
            };
            vec![
                "Строгая типизация (`TypeScript strict: true`) обязательна, запрещен `any`."
                    .to_string(),
                "Все зависимости фиксируются строго в lockfile (`pnpm-lock.yaml` / `bun.lock`)."
                    .to_string(),
                format!(
                    "Форматирование и линтинг через `{}` без отключения проверок.",
                    fmt_lint
                ),
            ]
        }
        ProjectType::Python => {
            let ruff_check = if with_rtk {
                "rtk ruff check"
            } else {
                "ruff check"
            };
            let ruff_fmt = if with_rtk {
                "rtk ruff format"
            } else {
                "ruff format"
            };
            vec![
                "Все зависимости фиксируются через `pyproject.toml` (uv/poetry).".to_string(),
                "Обязательны type hints для аргументов и возвращаемых значений функций."
                    .to_string(),
                format!("Код валидируется через `{}` и `{}`.", ruff_check, ruff_fmt),
            ]
        }
        ProjectType::Go => {
            let gofmt = if with_rtk { "rtk gofmt" } else { "gofmt" };
            let golangci = if with_rtk {
                "rtk golangci-lint"
            } else {
                "golangci-lint"
            };
            vec![
                "Структура пакетов должна следовать канону: `cmd/`, `internal/`, `pkg/`."
                    .to_string(),
                "Все ошибки должны обрабатываться явно (никаких проигнорированных `err`)."
                    .to_string(),
                format!(
                    "Соблюдать форматирование `{}` и проверки `{}`.",
                    gofmt, golangci
                ),
            ]
        }
        ProjectType::DevOps => vec![
            "Вся инфраструктура строго декларативна (IaC), запрещены ручные мутации в проде."
                .to_string(),
            "Все пароли и API-ключи шифруются через SOPS / Age / Vault, запрещен коммит `.env`."
                .to_string(),
        ],
        ProjectType::Kotlin => vec![
            "Код форматируется согласно Kotlin Coding Conventions (ktlint).".to_string(),
            "Предпочитать неизменяемые структуры данных (`val`, immutable collections)."
                .to_string(),
        ],
        ProjectType::Java => vec![
            "Соблюдать стандартную структуру пакетов Maven/Gradle (`src/main/java`).".to_string(),
            "Обрабатывать исключения явно, избегать пустых catch-блоков.".to_string(),
        ],
        ProjectType::OneC => vec![
            "Соблюдать стандарты разработки платформы BSL (BSL/MDO).".to_string(),
            "Проверять код статическим анализатором BSL LS / vrunner.".to_string(),
        ],
        ProjectType::Generic => vec![
            "Поддерживать актуальность карт модулей и документации архитектуры.".to_string(),
            "Все изменения фиксируются через атомарные и типизированные коммиты.".to_string(),
        ],
    }
}

pub(crate) mod mise;
pub use mise::{parse_mise_tasks, MiseTasks};

pub(crate) mod gradle;
pub use gradle::parse_gradle_workspace;

pub(crate) mod tests_classifier;

#[cfg(test)]
mod tests;
