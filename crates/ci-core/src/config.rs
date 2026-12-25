//! Cross-platform configuration hierarchy, path resolution, and binary detection (D10–D12, D16, D19, D28).

use anyhow::{bail, Context, Result};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::{Mutex, PoisonError};

/// Default language for generated knowledge base content.
pub const DEFAULT_LANGUAGE: &str = "ru";

/// Default hard ceiling of tokens per MCP response (D19).
pub const DEFAULT_MAX_RESPONSE_TOKENS: usize = 4000;

/// Default token size above which a module is split into per-module subsystems.
pub const DEFAULT_SPLIT_THRESHOLD_TOKENS: usize = 15_000;

/// Smallest `max_response_tokens` that fits a paginated reply's cursor footer.
pub const MIN_RESPONSE_TOKENS: usize = 64;

/// Default deterministic role fallback sentinel (D16).
pub const ROLE_NONE: &str = "none";

/// Cross-platform resolved paths for configuration, central L0–L2 storage, cache, and telemetry (D1, D10, D28).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StoragePaths {
    /// Primary global configuration path:
    /// `$XDG_CONFIG_HOME/context-init/config.toml` or `~/.config/context-init/config.toml`.
    pub global_config_path: PathBuf,
    /// Optional platform fallback global config path (e.g. `%APPDATA%\context-init\config.toml` on Windows).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_global_config_path: Option<PathBuf>,
    /// Project-level configuration path: `<repo>/.context-init.toml`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_config_path: Option<PathBuf>,
    /// Base data directory: `$XDG_DATA_HOME/context-init` or `~/.local/share/context-init`.
    pub data_dir: PathBuf,
    /// Central L0–L2 projects root: `<data_dir>/projects`.
    pub projects_dir: PathBuf,
    /// Cache directory: `$XDG_CACHE_HOME/context-init` or `~/.cache/context-init`.
    pub cache_dir: PathBuf,
    /// Telemetry directory: `<data_dir>/telemetry`.
    pub telemetry_dir: PathBuf,
}

impl StoragePaths {
    /// Resolves storage and configuration paths using the current process environment and OS directories.
    pub fn resolve(repo_root: Option<&Path>) -> Self {
        Self::resolve_with_env(repo_root, None, |key| std::env::var(key).ok())
    }

    /// Resolves storage and configuration paths using an injected home directory and environment lookup.
    pub fn resolve_with_env<F>(
        repo_root: Option<&Path>,
        home_dir: Option<&Path>,
        get_env: F,
    ) -> Self
    where
        F: Fn(&str) -> Option<String>,
    {
        let non_empty_env = |name: &str| -> Option<PathBuf> {
            get_env(name)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };

        let non_empty_path = |p: PathBuf| -> Option<PathBuf> {
            if p.to_string_lossy().trim().is_empty() {
                None
            } else {
                Some(p)
            }
        };

        let effective_home = home_dir
            .map(Path::to_path_buf)
            .and_then(non_empty_path)
            .or_else(|| non_empty_env("HOME"))
            .or_else(|| non_empty_env("USERPROFILE"))
            .or_else(|| dirs_next::home_dir().and_then(non_empty_path))
            .unwrap_or_else(|| PathBuf::from("."));

        let appdata_config = non_empty_env("APPDATA")
            .or_else(|| {
                if cfg!(windows) {
                    dirs_next::config_dir()
                } else {
                    None
                }
            })
            .map(|dir| dir.join("context-init").join("config.toml"));

        let custom_cfg = non_empty_env("CONTEXT_INIT_CONFIG");
        let xdg_config = non_empty_env("XDG_CONFIG_HOME");
        let has_explicit_config_env = custom_cfg.is_some() || xdg_config.is_some();

        let global_config_path = if let Some(custom_cfg) = custom_cfg {
            custom_cfg
        } else if let Some(xdg_config) = xdg_config {
            xdg_config.join("context-init").join("config.toml")
        } else {
            effective_home
                .join(".config")
                .join("context-init")
                .join("config.toml")
        };

        let fallback_global_config_path = if has_explicit_config_env {
            None
        } else {
            appdata_config.filter(|p| p != &global_config_path)
        };

        let data_dir = if let Some(xdg_data) = non_empty_env("XDG_DATA_HOME") {
            xdg_data.join("context-init")
        } else {
            effective_home
                .join(".local")
                .join("share")
                .join("context-init")
        };

        let projects_dir = data_dir.join("projects");
        let telemetry_dir = data_dir.join("telemetry");

        let cache_dir = if let Some(xdg_cache) = non_empty_env("XDG_CACHE_HOME") {
            xdg_cache.join("context-init")
        } else {
            effective_home.join(".cache").join("context-init")
        };

        let project_config_path = repo_root.map(|root| root.join(".context-init.toml"));

        Self {
            global_config_path,
            fallback_global_config_path,
            project_config_path,
            data_dir,
            projects_dir,
            cache_dir,
            telemetry_dir,
        }
    }

    /// Returns the central L0–L2 storage directory for a given `project_id`:
    /// `<data_dir>/projects/<project-id>`.
    pub fn project_storage_dir(&self, project_id: &str) -> PathBuf {
        self.projects_dir.join(project_id)
    }

    /// Returns the central knowledge directory for a given `project_id` (D1, D21).
    pub fn project_knowledge_dir(&self, project_id: &str) -> PathBuf {
        self.project_storage_dir(project_id)
    }

    /// Returns the effective global config path to read from (falling back to `%APPDATA%` if primary does not exist).
    pub fn effective_global_config_path(&self) -> &Path {
        if !self.global_config_path.exists() {
            if let Some(ref fallback) = self.fallback_global_config_path {
                if fallback.exists() {
                    return fallback.as_path();
                }
            }
        }
        self.global_config_path.as_path()
    }

    /// Formats resolved paths for `context-init config path`.
    pub fn format_paths(&self, project_id: Option<&str>) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "global_config: {}\n",
            self.effective_global_config_path().display()
        ));
        if let Some(ref proj_cfg) = self.project_config_path {
            out.push_str(&format!("project_config: {}\n", proj_cfg.display()));
        }
        out.push_str(&format!("data_dir: {}\n", self.data_dir.display()));
        out.push_str(&format!("projects_dir: {}\n", self.projects_dir.display()));
        if let Some(pid) = project_id {
            out.push_str(&format!(
                "project_storage_dir: {}\n",
                self.project_storage_dir(pid).display()
            ));
        }
        out.push_str(&format!("cache_dir: {}\n", self.cache_dir.display()));
        out.push_str(&format!(
            "telemetry_dir: {}\n",
            self.telemetry_dir.display()
        ));
        out
    }
}

/// RTK terminal integration mode (D12).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum RtkMode {
    /// Automatically enable RTK if `rtk` (or `rtk.exe`) is available in `PATH`.
    #[default]
    Auto,
    /// Force RTK prefixing on.
    On,
    /// Disable RTK prefixing.
    Off,
}

impl RtkMode {
    /// Returns string representation (`"auto"`, `"on"`, `"off"`).
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::On => "on",
            Self::Off => "off",
        }
    }

    /// Resolves whether RTK is active given the current process `PATH`.
    pub fn is_active(&self) -> bool {
        resolve_rtk_active(*self)
    }

    /// Resolves whether RTK is active given an explicit `PATH` value.
    pub fn is_active_with_path(&self, path_var: Option<&OsStr>) -> bool {
        resolve_rtk_active_with_path(*self, path_var)
    }
}

impl fmt::Display for RtkMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for RtkMode {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "on" | "true" | "1" => Ok(Self::On),
            "off" | "false" | "0" => Ok(Self::Off),
            other => bail!(
                "Invalid RtkMode '{}': expected 'auto', 'on', or 'off'",
                other
            ),
        }
    }
}

/// Where the L0–L2 knowledge base lives: inside the repository or in the central data dir.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum StorageMode {
    /// `<repo>/.context-init/knowledge/`, committed with the code.
    #[default]
    Repo,
    /// `~/.local/share/context-init/projects/<project-id>/`.
    Central,
}

impl StorageMode {
    /// Returns string representation (`"repo"`, `"central"`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Repo => "repo",
            Self::Central => "central",
        }
    }
}

impl FromStr for StorageMode {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "repo" => Ok(Self::Repo),
            "central" => Ok(Self::Central),
            other => bail!("Invalid storage '{}': expected 'repo' or 'central'", other),
        }
    }
}

/// Checks whether a binary is available in the current process `PATH`, accounting for `.exe` on Windows (D12).
pub fn is_binary_available(bin_name: &str) -> bool {
    let path_var = std::env::var_os("PATH");
    is_binary_available_in_path(bin_name, path_var.as_deref())
}

/// Checks whether a binary is available in the provided `PATH` value, checking both `<bin>` and `<bin>.exe`.
pub fn is_binary_available_in_path(bin_name: &str, path_var: Option<&OsStr>) -> bool {
    let Some(path_var) = path_var else {
        return false;
    };
    is_binary_available_in_dirs(bin_name, std::env::split_paths(path_var))
}

/// Checks whether a binary is available in an iterator of directories, accounting for `.exe` suffix.
pub fn is_binary_available_in_dirs<I, P>(bin_name: &str, dirs: I) -> bool
where
    I: IntoIterator<Item = P>,
    P: AsRef<Path>,
{
    let trimmed = bin_name.trim();
    if trimmed.is_empty() {
        return false;
    }

    let has_exe_suffix = trimmed.to_ascii_lowercase().ends_with(".exe");
    let exe_candidate_name = if has_exe_suffix {
        None
    } else {
        Some(format!("{trimmed}.exe"))
    };

    for dir in dirs {
        let dir_path = dir.as_ref();
        if dir_path.join(trimmed).is_file() {
            return true;
        }
        if let Some(ref exe_name) = exe_candidate_name {
            if dir_path.join(exe_name).is_file() {
                return true;
            }
        }
    }
    false
}

/// Convenience check for `rtk` binary availability in `PATH`.
pub fn is_rtk_available() -> bool {
    is_binary_available("rtk")
}

/// Resolves whether RTK integration is active based on `RtkMode` and `PATH` detection (D12).
pub fn resolve_rtk_active(mode: RtkMode) -> bool {
    let path_var = std::env::var_os("PATH");
    resolve_rtk_active_with_path(mode, path_var.as_deref())
}

/// Resolves whether RTK integration is active using an explicit `PATH` value.
pub fn resolve_rtk_active_with_path(mode: RtkMode, path_var: Option<&OsStr>) -> bool {
    match mode {
        RtkMode::On => true,
        RtkMode::Off => false,
        RtkMode::Auto => is_binary_available_in_path("rtk", path_var),
    }
}

/// External tool integrations configuration (`[integrations]`, D12).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct IntegrationsConfig {
    /// RTK mode: `"auto"`, `"on"`, or `"off"`.
    #[serde(default)]
    pub rtk: RtkMode,
}

impl IntegrationsConfig {
    /// Resolves whether RTK is active for this configuration in the current process `PATH`.
    pub fn resolve_rtk_active(&self) -> bool {
        resolve_rtk_active(self.rtk)
    }

    /// Resolves whether RTK is active for this configuration given an explicit `PATH`.
    pub fn resolve_rtk_active_with_path(&self, path_var: Option<&OsStr>) -> bool {
        resolve_rtk_active_with_path(self.rtk, path_var)
    }
}

/// Supported LLM provider kinds (`[models.<alias>]`, D14–D15).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ModelKind {
    /// Local or remote Ollama HTTP API (`D14`).
    Ollama,
    /// CLI command provider via stdin/stdout template (`claude -p`, `gemini -p`, `agy -p`, `codex exec`, `D14`).
    Command,
    /// Agent work-package delegation submitted via `context_submit` (`D14`).
    Agent,
    /// OpenAI-compatible HTTP endpoint extension point (`D15`).
    OpenaiCompat,
    /// Anthropic HTTP API extension point (`D15`).
    Anthropic,
    /// Gemini HTTP API extension point (`D15`).
    Gemini,
    /// MCP `sampling/createMessage` extension point (`D15`).
    Sampling,
}

impl ModelKind {
    /// Canonical string identifier for the model provider kind.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Ollama => "ollama",
            Self::Command => "command",
            Self::Agent => "agent",
            Self::OpenaiCompat => "openai_compat",
            Self::Anthropic => "anthropic",
            Self::Gemini => "gemini",
            Self::Sampling => "sampling",
        }
    }
}

impl fmt::Display for ModelKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ModelKind {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "ollama" => Ok(Self::Ollama),
            "command" => Ok(Self::Command),
            "agent" => Ok(Self::Agent),
            "openai_compat" => Ok(Self::OpenaiCompat),
            "anthropic" => Ok(Self::Anthropic),
            "gemini" => Ok(Self::Gemini),
            "sampling" => Ok(Self::Sampling),
            other => bail!(
                "Unknown model kind '{}': expected one of ollama, command, agent, openai_compat, anthropic, gemini, sampling",
                other
            ),
        }
    }
}

/// Configuration for a named model alias under `[models.<alias>]` (D14–D16).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ModelConfig {
    /// Provider kind (`ollama`, `command`, `agent`, `openai_compat`, `anthropic`, `gemini`, `sampling`).
    pub kind: ModelKind,
    /// Optional model identifier (e.g. `"qwen2.5:14b-ctx64k"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Optional HTTP endpoint URL (e.g. `"http://127.0.0.1:11434"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    /// Optional CLI command and arguments for `kind = "command"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<Vec<String>>,
    /// Optional request timeout in milliseconds.
    #[serde(default, alias = "timeout", skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    /// Optional maximum input token budget for this provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_input_tokens: Option<usize>,
}

/// Execution role identifiers (D16).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum RoleKind {
    /// Initial knowledge base generation (`init`).
    Init,
    /// Incremental card refresh and staleness update (`update`).
    Update,
    /// Task digest synthesis (`task`).
    Task,
    /// Search query expansion and top-N reranking (`search`).
    Search,
}

impl RoleKind {
    /// Every role, in declaration order.
    pub const ALL: [Self; 4] = [Self::Init, Self::Update, Self::Task, Self::Search];

    /// Returns the canonical lowercase role name.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Init => "init",
            Self::Update => "update",
            Self::Task => "task",
            Self::Search => "search",
        }
    }
}

impl fmt::Display for RoleKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for RoleKind {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "init" => Ok(Self::Init),
            "update" => Ok(Self::Update),
            "task" => Ok(Self::Task),
            "search" => Ok(Self::Search),
            other => bail!(
                "Unknown role '{}': expected 'init', 'update', 'task', or 'search'",
                other
            ),
        }
    }
}

fn default_role_chain() -> Vec<String> {
    vec![ROLE_NONE.to_string()]
}

/// Role-to-model fallback chains (`[roles]`, D16).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RolesConfig {
    /// Fallback chain of model aliases for `init` (`"none"` = deterministic mode).
    #[serde(default = "default_role_chain")]
    pub init: Vec<String>,
    /// Fallback chain of model aliases for `update`.
    #[serde(default = "default_role_chain")]
    pub update: Vec<String>,
    /// Fallback chain of model aliases for `task`.
    #[serde(default = "default_role_chain")]
    pub task: Vec<String>,
    /// Fallback chain of model aliases for `search`.
    #[serde(default = "default_role_chain")]
    pub search: Vec<String>,
}

impl Default for RolesConfig {
    fn default() -> Self {
        Self {
            init: default_role_chain(),
            update: default_role_chain(),
            task: default_role_chain(),
            search: default_role_chain(),
        }
    }
}

impl RolesConfig {
    /// Returns the fallback chain for a given `RoleKind`.
    pub fn get(&self, role: RoleKind) -> &[String] {
        match role {
            RoleKind::Init => &self.init,
            RoleKind::Update => &self.update,
            RoleKind::Task => &self.task,
            RoleKind::Search => &self.search,
        }
    }

    /// Returns the fallback chain for a role by name (`"init"`, `"update"`, `"task"`, `"search"`).
    pub fn get_by_name(&self, role: &str) -> Option<&[String]> {
        RoleKind::from_str(role).ok().map(|rk| self.get(rk))
    }

    /// Sets the fallback chain for a given `RoleKind`.
    pub fn set(&mut self, role: RoleKind, chain: Vec<String>) {
        match role {
            RoleKind::Init => self.init = chain,
            RoleKind::Update => self.update = chain,
            RoleKind::Task => self.task = chain,
            RoleKind::Search => self.search = chain,
        }
    }

    /// Sets the fallback chain for a role by name.
    pub fn set_by_name(&mut self, role: &str, chain: Vec<String>) -> Result<()> {
        let rk = RoleKind::from_str(role)?;
        self.set(rk, chain);
        Ok(())
    }

    /// Overrides all roles to use a single model alias (`--model <alias>`).
    pub fn set_all(&mut self, alias: &str) {
        let chain = split_model_chain(alias);
        for role in RoleKind::ALL {
            self.set(role, chain.clone());
        }
    }
}

/// Aliases of a comma-separated chain string (`--model`, `--role` and their env variables).
fn split_model_chain(alias: &str) -> Vec<String> {
    alias
        .split(',')
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .map(str::to_string)
        .collect()
}

/// Telemetry opt-in configuration (`[telemetry]`, D28).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TelemetryConfig {
    /// Opt-in telemetry recording flag (defaults to `false`).
    #[serde(default)]
    pub enabled: bool,
}

/// What `hook guard` does with a whole read of a large file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GuardMode {
    Deny,
    #[default]
    Hint,
    Off,
}

/// `[hooks.<agent>]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HarnessHookConfig {
    pub guard: GuardMode,
    /// A file with more lines than this is large.
    pub min_lines: usize,
}

impl Default for HarnessHookConfig {
    fn default() -> Self {
        Self {
            // Antigravity has no hint: there `hint` says nothing.
            guard: GuardMode::Hint,
            min_lines: 200,
        }
    }
}

/// `[hooks]`: one table per agent. Binaries older than this section reject it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HooksConfig {
    #[serde(rename = "claude-code", default)]
    pub claude_code: HarnessHookConfig,
    #[serde(default)]
    pub antigravity: HarnessHookConfig,
}

/// Command-line overrides with highest priority in the configuration cascade (D11, D16).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CliOverrides {
    /// Override `language`.
    pub language: Option<String>,
    /// Override `max_response_tokens`.
    pub max_response_tokens: Option<usize>,
    /// Override `touch_agents_md`.
    pub touch_agents_md: Option<bool>,
    /// Override `[integrations].rtk`.
    pub rtk: Option<RtkMode>,
    /// Global `--model <alias>` override applied across all roles before role-specific overrides (D16).
    pub model: Option<String>,
    /// Role-specific overrides (`--role <role>=<alias[,alias2,...]>`, D16).
    pub roles: BTreeMap<String, Vec<String>>,
    /// Override `[telemetry].enabled`.
    pub telemetry_enabled: Option<bool>,
}

impl CliOverrides {
    /// Parses a `--role <role>=<alias[,alias2]>` specification into `(RoleKind, Vec<String>)`.
    pub fn parse_role_override(spec: &str) -> Result<(RoleKind, Vec<String>)> {
        let Some((role_str, aliases_str)) = spec.split_once('=') else {
            bail!(
                "Invalid role override '{}': expected '<role>=<alias>'",
                spec
            );
        };
        let role = RoleKind::from_str(role_str)?;
        let chain = split_model_chain(aliases_str);
        if chain.is_empty() {
            bail!(
                "Invalid role override '{}': model alias after '=' cannot be empty",
                spec
            );
        }
        Ok((role, chain))
    }

    /// Builder helper to set `--model <alias>`.
    pub fn with_model(mut self, alias: impl Into<String>) -> Self {
        self.model = Some(alias.into());
        self
    }

    /// Builder helper to parse and insert a `--role <role>=<alias>` override.
    pub fn with_role_override(mut self, spec: &str) -> Result<Self> {
        let (role, chain) = Self::parse_role_override(spec)?;
        self.roles.insert(role.as_str().to_string(), chain);
        Ok(self)
    }

    /// Sets a role override chain directly.
    pub fn set_role(&mut self, role: impl Into<String>, chain: Vec<String>) {
        self.roles.insert(role.into(), chain);
    }
}

fn default_language() -> String {
    DEFAULT_LANGUAGE.to_string()
}

fn default_max_response_tokens() -> usize {
    DEFAULT_MAX_RESPONSE_TOKENS
}

fn default_split_threshold_tokens() -> usize {
    DEFAULT_SPLIT_THRESHOLD_TOKENS
}

fn default_workspace_roots() -> Vec<PathBuf> {
    let mut roots = vec![PathBuf::from("/data/projects")];
    if let Some(home) = std::env::var_os("HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
    {
        let p = home.join("projects");
        if !roots.contains(&p) {
            roots.push(p);
        }
    }
    roots
}

/// Layer of the configuration cascade that set a value (D11), lowest priority first.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ConfigOrigin {
    /// Built-in default: no layer set the key.
    #[default]
    Default,
    /// Global `config.toml`.
    Global,
    /// `<repo>/.context-init.toml`.
    Project,
    /// `CONTEXT_INIT_*` environment variables.
    Env,
    /// Extra file passed with `--config`.
    Extra,
    /// Command-line flags.
    Cli,
}

impl ConfigOrigin {
    /// Label shown by `config show`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Global => "global",
            Self::Project => "project",
            Self::Env => "env",
            Self::Extra => "--config",
            Self::Cli => "cli",
        }
    }
}

impl Serialize for ConfigOrigin {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

/// Dotted paths of every non-table value in `value`.
fn leaf_keys(value: &impl Serialize) -> Result<Vec<String>> {
    fn walk(prefix: &str, value: &serde_json::Value, out: &mut Vec<String>) {
        match value {
            serde_json::Value::Object(map) => {
                for (key, child) in map {
                    if prefix.is_empty() {
                        walk(key, child, out);
                    } else {
                        walk(&format!("{prefix}.{key}"), child, out);
                    }
                }
            }
            _ => out.push(prefix.to_string()),
        }
    }
    let value = serde_json::to_value(value).context("Failed to serialize configuration")?;
    let mut keys = Vec::new();
    walk("", &value, &mut keys);
    Ok(keys)
}

/// Complete resolved configuration for `context-init` (D1, D10–D12, D16, D19, D28).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Config {
    /// Target natural language for generated summaries and cards (default `"ru"`).
    #[serde(default = "default_language")]
    pub language: String,
    /// Hard upper bound on MCP response tokens (default `4000`, D19).
    #[serde(default = "default_max_response_tokens")]
    pub max_response_tokens: usize,
    /// Source size (BPE tokens) above which a module such as a workspace crate is split
    /// into per-module subsystems (default `15000`; `0` disables splitting).
    #[serde(default = "default_split_threshold_tokens")]
    pub split_threshold_tokens: usize,
    /// Workspace root directories searched when resolving relative multi-project roots.
    #[serde(default = "default_workspace_roots")]
    pub workspace_roots: Vec<PathBuf>,
    /// Whether to modify in-repo `AGENTS.md` by default (default `false`, D1).
    #[serde(default)]
    pub touch_agents_md: bool,
    /// Refresh a Git-stale L1 card on `context_get_subsystem` instead of only reporting it (default `false`, D2).
    #[serde(default)]
    pub auto_refresh: bool,
    /// File scope on top of `.gitignore` (`[scope]`, D9).
    #[serde(default)]
    pub scope: ScopeConfig,
    /// Knowledge base location (default `repo`).
    #[serde(default)]
    pub storage: StorageMode,
    /// External integrations configuration (`[integrations]`, D12).
    #[serde(default)]
    pub integrations: IntegrationsConfig,
    /// Named model provider definitions (`[models.<alias>]`, D14–D16).
    #[serde(default)]
    pub models: BTreeMap<String, ModelConfig>,
    /// Role fallback chains (`[roles]`, D16).
    #[serde(default)]
    pub roles: RolesConfig,
    /// Opt-in telemetry settings (`[telemetry]`, D28).
    #[serde(default)]
    pub telemetry: TelemetryConfig,
    /// Per-agent hook behaviour (`[hooks.<agent>]`).
    #[serde(default)]
    pub hooks: HooksConfig,
    /// Config files applied by `load` (not serialized).
    #[serde(skip)]
    #[schemars(skip)]
    pub loaded_sources: Vec<PathBuf>,
    /// Layer that set each key, for keys some layer set (not serialized).
    #[serde(skip)]
    #[schemars(skip)]
    pub origins: BTreeMap<String, ConfigOrigin>,
    /// Sections this version does not know, skipped by `load` (not serialized).
    #[serde(skip)]
    #[schemars(skip)]
    pub unknown_sections: Vec<String>,
}

/// `[scope]`: which files `init`, `update`, `pack` and `scan` look at, on top of `.gitignore` (D9).
/// `include`/`exclude` are globs relative to the project root; `extensions` are file extensions
/// without the dot. Empty lists mean "no restriction".
/// Hidden and service directories (`.agents`, `vendor`) must be named literally in `include`
/// (`.agents/**`); `**/*` does not open them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct ScopeConfig {
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub extensions: Vec<String>,
}

impl ScopeConfig {
    /// `true` when no restriction is configured.
    pub fn is_empty(&self) -> bool {
        self.include.is_empty() && self.exclude.is_empty() && self.extensions.is_empty()
    }
}

/// Alias for `Config`.
pub type AppConfig = Config;

impl Default for Config {
    fn default() -> Self {
        Self {
            language: default_language(),
            max_response_tokens: default_max_response_tokens(),
            split_threshold_tokens: default_split_threshold_tokens(),
            workspace_roots: default_workspace_roots(),
            touch_agents_md: false,
            auto_refresh: false,
            scope: ScopeConfig::default(),
            storage: StorageMode::default(),
            integrations: IntegrationsConfig::default(),
            models: BTreeMap::new(),
            roles: RolesConfig::default(),
            telemetry: TelemetryConfig::default(),
            hooks: HooksConfig::default(),
            loaded_sources: Vec::new(),
            origins: BTreeMap::new(),
            unknown_sections: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PartialIntegrationsConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    rtk: Option<RtkMode>,
    #[serde(rename = "mise", default, skip_serializing)]
    _legacy_mise: Option<bool>,
    #[serde(rename = "stow", default, skip_serializing)]
    _legacy_stow: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PartialRolesConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    init: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    update: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    task: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    search: Option<Vec<String>>,
}

impl PartialRolesConfig {
    fn set(&mut self, role: RoleKind, chain: Vec<String>) {
        let slot = match role {
            RoleKind::Init => &mut self.init,
            RoleKind::Update => &mut self.update,
            RoleKind::Task => &mut self.task,
            RoleKind::Search => &mut self.search,
        };
        *slot = Some(chain);
    }

    fn set_all(&mut self, alias: &str) {
        let chain = split_model_chain(alias);
        for role in RoleKind::ALL {
            self.set(role, chain.clone());
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PartialTelemetryConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    enabled: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PartialHarnessHookConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    guard: Option<GuardMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    min_lines: Option<usize>,
}

impl PartialHarnessHookConfig {
    fn apply(self, onto: &mut HarnessHookConfig) {
        if let Some(guard) = self.guard {
            onto.guard = guard;
        }
        if let Some(min_lines) = self.min_lines {
            onto.min_lines = min_lines;
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PartialHooksConfig {
    #[serde(rename = "claude-code", skip_serializing_if = "Option::is_none")]
    claude_code: Option<PartialHarnessHookConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    antigravity: Option<PartialHarnessHookConfig>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PartialModelConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<ModelKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    endpoint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    command: Option<Vec<String>>,
    #[serde(alias = "timeout", skip_serializing_if = "Option::is_none")]
    timeout_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_input_tokens: Option<usize>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PartialConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    language: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_response_tokens: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    split_threshold_tokens: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    touch_agents_md: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    auto_refresh: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    scope: Option<ScopeConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    storage: Option<StorageMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    integrations: Option<PartialIntegrationsConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    models: Option<BTreeMap<String, PartialModelConfig>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    roles: Option<PartialRolesConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    telemetry: Option<PartialTelemetryConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hooks: Option<PartialHooksConfig>,
    /// Top-level keys this version does not know.
    #[serde(flatten, skip_serializing)]
    unknown: BTreeMap<String, toml::Value>,
}

/// Warns about a skipped section once per process: one command loads the config several times.
fn warn_unknown_section(name: &str) {
    static WARNED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    let mut warned = WARNED.lock().unwrap_or_else(PoisonError::into_inner);
    if warned.insert(name.to_string()) {
        eprintln!("context-init: warning: unknown config section [{name}] is skipped");
    }
}

impl Config {
    /// Loads the configuration using the full priority cascade (D11):
    /// `CliOverrides` > `ENV (CONTEXT_INIT_*)` > `<repo>/.context-init.toml` > global `config.toml` > built-in defaults.
    pub fn load(repo_root: Option<&Path>, cli: &CliOverrides) -> Result<Self> {
        Self::load_with_env(repo_root, None, |k| std::env::var(k).ok(), cli)
    }

    /// Loads configuration from filesystem paths resolved via an injected environment and home directory.
    pub fn load_with_env<F>(
        repo_root: Option<&Path>,
        home_dir: Option<&Path>,
        get_env: F,
        cli: &CliOverrides,
    ) -> Result<Self>
    where
        F: Fn(&str) -> Option<String>,
    {
        let paths = StoragePaths::resolve_with_env(repo_root, home_dir, &get_env);
        let global_path = paths.effective_global_config_path();
        let global_toml = if global_path.is_file() {
            Some(
                fs::read_to_string(global_path)
                    .with_context(|| format!("Failed to read global config {:?}", global_path))?,
            )
        } else {
            None
        };

        let project_toml =
            if let Some(ref proj_path) = paths.project_config_path {
                if proj_path.is_file() {
                    Some(fs::read_to_string(proj_path).with_context(|| {
                        format!("Failed to read project config {:?}", proj_path)
                    })?)
                } else {
                    None
                }
            } else {
                None
            };

        let mut cfg = Self::from_layers(
            global_toml.as_deref(),
            project_toml.as_deref(),
            get_env,
            cli,
        )?;
        if global_toml.is_some() {
            cfg.loaded_sources.push(global_path.to_path_buf());
        }
        if let (Some(_), Some(path)) = (&project_toml, &paths.project_config_path) {
            cfg.loaded_sources.push(path.clone());
        }
        if cfg.max_response_tokens < MIN_RESPONSE_TOKENS {
            eprintln!(
                "context-init: warning: max_response_tokens = {} is below {MIN_RESPONSE_TOKENS}; replies may exceed it",
                cfg.max_response_tokens
            );
        }
        Ok(cfg)
    }

    /// Resolves configuration from raw TOML strings, an environment lookup function, and `CliOverrides` (D11).
    pub fn from_layers<F>(
        global_toml: Option<&str>,
        project_toml: Option<&str>,
        get_env: F,
        cli: &CliOverrides,
    ) -> Result<Self>
    where
        F: Fn(&str) -> Option<String>,
    {
        let mut cfg = Self::default();

        if let Some(gt) = global_toml {
            cfg.apply_toml_layer(gt, ConfigOrigin::Global)
                .context("Failed to parse global config.toml")?;
        }

        if let Some(pt) = project_toml {
            cfg.apply_toml_layer(pt, ConfigOrigin::Project)
                .context("Failed to parse project .context-init.toml")?;
        }

        cfg.apply_env(&get_env)?;
        cfg.apply_cli_overrides(cli)?;

        Ok(cfg)
    }

    /// Applies a partial TOML layer onto `self` as a `--config` file.
    pub fn apply_toml_str(&mut self, toml_content: &str) -> Result<()> {
        self.apply_toml_layer(toml_content, ConfigOrigin::Extra)
    }

    fn apply_toml_layer(&mut self, toml_content: &str, origin: ConfigOrigin) -> Result<()> {
        let mut partial: PartialConfig = toml::from_str(toml_content)?;
        // Projects may pin different versions while sharing one global config, so a section
        // of a newer version must not stop an older one. A lone key is most likely a typo.
        for (name, value) in std::mem::take(&mut partial.unknown) {
            if !value.is_table() {
                bail!("unknown field `{name}`");
            }
            warn_unknown_section(&name);
            if !self.unknown_sections.contains(&name) {
                self.unknown_sections.push(name);
            }
        }
        self.apply_partial(partial, origin)
    }

    /// Merges one layer and records `origin` for every leaf key it carries.
    fn apply_partial(&mut self, partial: PartialConfig, origin: ConfigOrigin) -> Result<()> {
        let keys = leaf_keys(&partial)?;
        if let Some(lang) = partial.language {
            self.language = lang;
        }
        if let Some(max_tokens) = partial.max_response_tokens {
            self.max_response_tokens = max_tokens;
        }
        if let Some(threshold) = partial.split_threshold_tokens {
            self.split_threshold_tokens = threshold;
        }
        if let Some(touch) = partial.touch_agents_md {
            self.touch_agents_md = touch;
        }
        if let Some(refresh) = partial.auto_refresh {
            self.auto_refresh = refresh;
        }
        if let Some(scope) = partial.scope {
            self.scope = scope;
        }
        if let Some(storage) = partial.storage {
            self.storage = storage;
        }
        if let Some(integrations) = partial.integrations {
            if let Some(rtk) = integrations.rtk {
                self.integrations.rtk = rtk;
            }
        }
        if let Some(models) = partial.models {
            for (alias, pm) in models {
                if let Some(existing) = self.models.get_mut(&alias) {
                    if let Some(kind) = pm.kind {
                        existing.kind = kind;
                    }
                    if pm.model.is_some() {
                        existing.model = pm.model;
                    }
                    if pm.endpoint.is_some() {
                        existing.endpoint = pm.endpoint;
                    }
                    if pm.command.is_some() {
                        existing.command = pm.command;
                    }
                    if pm.timeout_ms.is_some() {
                        existing.timeout_ms = pm.timeout_ms;
                    }
                    if pm.max_input_tokens.is_some() {
                        existing.max_input_tokens = pm.max_input_tokens;
                    }
                } else {
                    let Some(kind) = pm.kind else {
                        bail!(
                            "Model alias '{}' in [models.{}] is missing required field 'kind'",
                            alias,
                            alias
                        );
                    };
                    self.models.insert(
                        alias,
                        ModelConfig {
                            kind,
                            model: pm.model,
                            endpoint: pm.endpoint,
                            command: pm.command,
                            timeout_ms: pm.timeout_ms,
                            max_input_tokens: pm.max_input_tokens,
                        },
                    );
                }
            }
        }
        if let Some(roles) = partial.roles {
            if let Some(init) = roles.init {
                self.roles.init = init;
            }
            if let Some(update) = roles.update {
                self.roles.update = update;
            }
            if let Some(task) = roles.task {
                self.roles.task = task;
            }
            if let Some(search) = roles.search {
                self.roles.search = search;
            }
        }
        if let Some(telemetry) = partial.telemetry {
            if let Some(enabled) = telemetry.enabled {
                self.telemetry.enabled = enabled;
            }
        }
        if let Some(hooks) = partial.hooks {
            if let Some(claude_code) = hooks.claude_code {
                claude_code.apply(&mut self.hooks.claude_code);
            }
            if let Some(antigravity) = hooks.antigravity {
                antigravity.apply(&mut self.hooks.antigravity);
            }
        }
        self.origins
            .extend(keys.into_iter().map(|key| (key, origin)));
        Ok(())
    }

    /// Every leaf key of the effective configuration with the layer that set it.
    pub fn key_origins(&self) -> Result<BTreeMap<String, ConfigOrigin>> {
        Ok(leaf_keys(self)?
            .into_iter()
            .map(|key| {
                let origin = self.origins.get(&key).copied().unwrap_or_default();
                (key, origin)
            })
            .collect())
    }

    /// Roles whose fallback chain reaches `none` before any model, so no LLM is called.
    pub fn llm_disabled_roles(&self) -> Vec<RoleKind> {
        RoleKind::ALL
            .into_iter()
            .filter(|role| {
                self.roles
                    .get(*role)
                    .iter()
                    .map(|alias| alias.trim())
                    .find(|alias| !alias.is_empty())
                    .is_none_or(|alias| alias.eq_ignore_ascii_case(ROLE_NONE))
            })
            .collect()
    }

    /// Applies `CONTEXT_INIT_*` environment variable overrides onto `self`.
    pub fn apply_env<F>(&mut self, get_env: &F) -> Result<()>
    where
        F: Fn(&str) -> Option<String>,
    {
        let non_empty = |key: &str| -> Option<String> {
            get_env(key)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };

        let mut partial = PartialConfig::default();
        let mut integrations = PartialIntegrationsConfig::default();
        let mut roles = PartialRolesConfig::default();

        partial.language = non_empty("CONTEXT_INIT_LANGUAGE");

        if let Some(tokens_str) = non_empty("CONTEXT_INIT_MAX_RESPONSE_TOKENS") {
            let tokens: usize = tokens_str.parse().with_context(|| {
                format!(
                    "Invalid CONTEXT_INIT_MAX_RESPONSE_TOKENS value '{}'",
                    tokens_str
                )
            })?;
            partial.max_response_tokens = Some(tokens);
        }

        if let Some(threshold_str) = non_empty("CONTEXT_INIT_SPLIT_THRESHOLD_TOKENS") {
            partial.split_threshold_tokens = Some(threshold_str.parse().with_context(|| {
                format!(
                    "Invalid CONTEXT_INIT_SPLIT_THRESHOLD_TOKENS value '{}'",
                    threshold_str
                )
            })?);
        }

        if let Some(refresh_str) = non_empty("CONTEXT_INIT_AUTO_REFRESH") {
            partial.auto_refresh = Some(parse_env_bool("CONTEXT_INIT_AUTO_REFRESH", &refresh_str)?);
        }

        if let Some(touch_str) = non_empty("CONTEXT_INIT_TOUCH_AGENTS_MD") {
            partial.touch_agents_md =
                Some(parse_env_bool("CONTEXT_INIT_TOUCH_AGENTS_MD", &touch_str)?);
        }

        if let Some(storage_str) = non_empty("CONTEXT_INIT_STORAGE") {
            partial.storage = Some(StorageMode::from_str(&storage_str)?);
        }

        if let Some(rtk_str) =
            non_empty("CONTEXT_INIT_RTK").or_else(|| non_empty("CONTEXT_INIT_INTEGRATIONS_RTK"))
        {
            integrations.rtk = Some(RtkMode::from_str(&rtk_str)?);
        }

        if let Some(tel_str) = non_empty("CONTEXT_INIT_TELEMETRY_ENABLED")
            .or_else(|| non_empty("CONTEXT_INIT_TELEMETRY"))
        {
            partial.telemetry = Some(PartialTelemetryConfig {
                enabled: Some(parse_env_bool("CONTEXT_INIT_TELEMETRY_ENABLED", &tel_str)?),
            });
        }

        if let Some(model_alias) = non_empty("CONTEXT_INIT_MODEL") {
            roles.set_all(&model_alias);
        }

        for (env_key, role_kind) in [
            ("CONTEXT_INIT_ROLE_INIT", RoleKind::Init),
            ("CONTEXT_INIT_ROLE_UPDATE", RoleKind::Update),
            ("CONTEXT_INIT_ROLE_TASK", RoleKind::Task),
            ("CONTEXT_INIT_ROLE_SEARCH", RoleKind::Search),
        ] {
            if let Some(val) = non_empty(env_key) {
                let chain = split_model_chain(&val);
                if !chain.is_empty() {
                    roles.set(role_kind, chain);
                }
            }
        }

        partial.integrations = Some(integrations);
        partial.roles = Some(roles);
        self.apply_partial(partial, ConfigOrigin::Env)
    }

    /// Applies `CliOverrides` onto `self` (highest priority in D11).
    pub fn apply_cli_overrides(&mut self, cli: &CliOverrides) -> Result<()> {
        let mut roles = PartialRolesConfig::default();
        if let Some(ref model_alias) = cli.model {
            roles.set_all(model_alias);
        }
        for (role_name, chain) in &cli.roles {
            if chain.is_empty() {
                bail!(
                    "CLI role override for '{}' cannot have an empty chain",
                    role_name
                );
            }
            roles.set(RoleKind::from_str(role_name)?, chain.clone());
        }
        let partial = PartialConfig {
            language: cli.language.clone(),
            max_response_tokens: cli.max_response_tokens,
            touch_agents_md: cli.touch_agents_md,
            integrations: Some(PartialIntegrationsConfig {
                rtk: cli.rtk,
                ..PartialIntegrationsConfig::default()
            }),
            roles: Some(roles),
            telemetry: Some(PartialTelemetryConfig {
                enabled: cli.telemetry_enabled,
            }),
            ..PartialConfig::default()
        };
        self.apply_partial(partial, ConfigOrigin::Cli)
    }

    /// Validates configuration invariants; fails with every problem found by [`Config::lint`].
    pub fn validate(&self) -> Result<()> {
        let problems = self.lint();
        if !problems.is_empty() {
            bail!("Invalid configuration:\n- {}", problems.join("\n- "));
        }
        Ok(())
    }

    /// Lists every configuration problem (D11, D16, D19) without failing fast:
    /// `max_response_tokens >= MIN_RESPONSE_TOKENS`, non-empty `language`, `command` models
    /// with a command, `ollama` endpoints that are http(s) URLs, and role chains whose
    /// aliases are `none` or defined in `[models]`.
    pub fn lint(&self) -> Vec<String> {
        let mut problems: Vec<String> = self
            .unknown_sections
            .iter()
            .map(|name| format!("unknown section [{name}]: a typo or a setting of a newer version"))
            .collect();
        if self.max_response_tokens < MIN_RESPONSE_TOKENS {
            problems.push(format!(
                "max_response_tokens = {} is below the minimum of {MIN_RESPONSE_TOKENS} (a paginated reply's footer alone needs ~50 tokens)",
                self.max_response_tokens
            ));
        }
        if self.language.trim().is_empty() {
            problems.push("language must not be empty".to_string());
        }
        for (alias, model_cfg) in &self.models {
            if model_cfg.kind == ModelKind::Command {
                let valid_cmd = model_cfg
                    .command
                    .as_ref()
                    .is_some_and(|cmd| !cmd.is_empty() && !cmd[0].trim().is_empty());
                if !valid_cmd {
                    problems.push(format!(
                        "model '{alias}' with kind = 'command' must specify a non-empty 'command' list"
                    ));
                }
            }
            if model_cfg.kind == ModelKind::Ollama {
                if let Some(endpoint) = &model_cfg.endpoint {
                    let host = endpoint
                        .strip_prefix("http://")
                        .or_else(|| endpoint.strip_prefix("https://"));
                    if host.is_none_or(|h| h.trim().is_empty()) {
                        problems.push(format!(
                            "model '{alias}': endpoint '{endpoint}' must be an http:// or https:// URL"
                        ));
                    }
                }
            }
        }
        for role in RoleKind::ALL {
            let chain = self.roles.get(role);
            if chain.is_empty() {
                problems.push(format!("role '{role}' fallback chain must not be empty"));
            }
            for alias in chain {
                let trimmed = alias.trim();
                if trimmed.is_empty() {
                    problems.push(format!("role '{role}' contains an empty model alias"));
                } else if trimmed != ROLE_NONE && !self.models.contains_key(trimmed) {
                    problems.push(format!(
                        "role '{role}' references unknown model alias '{trimmed}' (not in [models] and not 'none')"
                    ));
                }
            }
        }
        problems
    }

    /// Config files actually applied by [`Config::load`], lowest priority first.
    pub fn loaded_sources(&self) -> &[PathBuf] {
        &self.loaded_sources
    }

    /// Serializes the effective configuration as formatted TOML (`context-init config show`).
    pub fn show_toml(&self) -> Result<String> {
        toml::to_string_pretty(self).context("Failed to serialize configuration to TOML")
    }

    /// Generates a documented template TOML configuration (`context-init config init`).
    pub fn default_template_toml() -> String {
        generate_template_toml()
    }

    /// Writes the template TOML configuration to `target_path` (`context-init config init`).
    pub fn init_config_file(target_path: &Path, force: bool) -> Result<PathBuf> {
        if target_path.exists() && !force {
            bail!(
                "Configuration file {:?} already exists (use force to overwrite)",
                target_path
            );
        }
        if let Some(parent) = target_path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("Failed to create config directory {:?}", parent))?;
        }
        let template = generate_template_toml();
        fs::write(target_path, template)
            .with_context(|| format!("Failed to write config file {:?}", target_path))?;
        Ok(target_path.to_path_buf())
    }

    /// Resolves whether RTK is active for this config in the current process environment.
    pub fn resolve_rtk_active(&self) -> bool {
        self.integrations.resolve_rtk_active()
    }
}

/// Generates the standard documented TOML configuration template (`config init`).
pub fn generate_template_toml() -> String {
    r#"# context-init configuration file
# Precedence, highest first: CLI flags, --config <FILE>, CONTEXT_INIT_* env variables,
# <repo>/.context-init.toml, global config.toml, built-in defaults.
language = "ru"                 # language of generated summaries and cards
max_response_tokens = 4000      # upper bound on the size of an MCP reply
split_threshold_tokens = 15000  # larger modules are split into subsystems; 0 disables
# true: `update`, `check` and MCP also maintain the AGENTS.md section
# (`init` writes it unless --no-agents-md).
touch_agents_md = false
auto_refresh = false            # true: MCP refreshes a Git-stale card instead of only reporting it

[integrations]
rtk = "auto"  # prefix generated commands with `rtk`: auto | on | off

# `local` is an alias you choose: add one [models.<alias>] table per model and use the alias
# in [roles], `--model <alias>` or `--role <role>=<alias>`.
# kind: ollama | command | agent (openai_compat, anthropic, gemini, sampling: not implemented yet).
#   ollama:  `endpoint` and `model` are required; pull the model first (`ollama pull <model>`).
#   command: `command = ["claude", "-p"]` is required; the prompt goes to stdin or replaces
#            {prompt} in an argument; the optional `model` replaces {model}.
#   agent:   no other field; an AI agent calling over MCP gets the prompt as a work package.
# Optional: `timeout_ms`, `max_input_tokens` (a larger request is not sent to this model).
[models.local]
kind = "ollama"
model = "qwen2.5:14b-ctx64k"
endpoint = "http://127.0.0.1:11434"
timeout_ms = 60000
max_input_tokens = 32000

# Each role tries its chain in order, moving on when a model fails.
# "none" means deterministic output, without an LLM.
# `init --deep` and `update --deep` are unrelated to models: they only extract
# signatures from the sources.
[roles]
init = ["local", "none"]
update = ["local", "none"]
task = ["local", "none"]
search = ["none"]

[telemetry]
enabled = false  # opt-in usage telemetry

# What `context-init hook guard` does with a whole read of a source file longer
# than `min_lines`: deny | hint | off. Binaries older than 0.10.0 reject the
# whole file with this section, so uncomment it once nothing here runs one.
# [hooks.claude-code]
# guard = "off"
# min_lines = 200
# [hooks.antigravity]
# guard = "off"      # `hint` means silence here
# min_lines = 200
"#
    .to_string()
}

fn parse_env_bool(var_name: &str, raw: &str) -> Result<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        other => bail!(
            "Invalid boolean value '{}' for environment variable {}",
            other,
            var_name
        ),
    }
}

/// Helper to build a platform `PATH` `OsString` from directory paths (useful for tests and cross-platform callers).
pub fn join_search_paths<I, P>(dirs: I) -> Result<OsString>
where
    I: IntoIterator<Item = P>,
    P: AsRef<OsStr>,
{
    std::env::join_paths(dirs).context("Failed to join search paths")
}

#[cfg(test)]
mod lint_tests {
    use super::*;

    fn cfg(toml: &str) -> Config {
        let mut c = Config::default();
        c.apply_toml_str(toml).unwrap();
        c
    }

    #[test]
    fn lint_clean_default_config() {
        assert!(Config::default().lint().is_empty());
    }

    #[test]
    fn lint_reports_each_rule() {
        let cases = [
            (
                "[roles]\ninit = [\"ghost\"]\n",
                "unknown model alias 'ghost'",
            ),
            ("[models.c]\nkind = \"command\"\n", "non-empty 'command'"),
            (
                "[models.o]\nkind = \"ollama\"\nendpoint = \"localhost:11434\"\n",
                "endpoint",
            ),
            ("max_response_tokens = 10\n", "64"),
            ("language = \" \"\n", "language"),
        ];
        for (toml, needle) in cases {
            let problems = cfg(toml).lint();
            assert_eq!(problems.len(), 1, "{toml:?} -> {problems:?}");
            assert!(problems[0].contains(needle), "{toml:?} -> {problems:?}");
        }
    }

    #[test]
    fn split_threshold_defaults_and_layers() {
        assert_eq!(
            Config::default().split_threshold_tokens,
            DEFAULT_SPLIT_THRESHOLD_TOKENS
        );
        assert_eq!(
            cfg("split_threshold_tokens = 0\n").split_threshold_tokens,
            0
        );
        let env = Config::from_layers(
            Some("split_threshold_tokens = 9000\n"),
            None,
            |k| (k == "CONTEXT_INIT_SPLIT_THRESHOLD_TOKENS").then(|| "20000".to_string()),
            &CliOverrides::default(),
        )
        .unwrap();
        assert_eq!(env.split_threshold_tokens, 20000);
    }

    #[test]
    fn lint_collects_all_problems() {
        let problems = cfg("max_response_tokens = 10\n[roles]\ninit = [\"ghost\"]\n").lint();
        assert_eq!(problems.len(), 2, "{problems:?}");
    }

    #[test]
    fn loaded_sources_lists_applied_files_in_order() {
        let dir = std::env::temp_dir().join(format!(
            "ci_cfg_sources_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let home = dir.join("home");
        let repo = dir.join("repo");
        fs::create_dir_all(home.join(".config/context-init")).unwrap();
        fs::create_dir_all(&repo).unwrap();
        fs::write(
            home.join(".config/context-init/config.toml"),
            "language = \"en\"\n",
        )
        .unwrap();
        fs::write(
            repo.join(".context-init.toml"),
            "max_response_tokens = 3000\n",
        )
        .unwrap();
        let c = Config::load_with_env(Some(&repo), Some(&home), |_| None, &CliOverrides::default())
            .unwrap();
        assert_eq!(c.loaded_sources().len(), 2, "{:?}", c.loaded_sources());
        assert!(c.loaded_sources()[1].ends_with(".context-init.toml"));
        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod storage_tests {
    use super::*;

    #[test]
    fn storage_defaults_to_repo() {
        assert_eq!(Config::default().storage, StorageMode::Repo);
    }

    #[test]
    fn storage_from_project_toml() {
        let mut c = Config::default();
        c.apply_toml_str("storage = \"central\"").unwrap();
        assert_eq!(c.storage, StorageMode::Central);
    }

    #[test]
    fn storage_env_overrides_file() {
        let c = Config::from_layers(
            None,
            Some("storage = \"central\""),
            |k| (k == "CONTEXT_INIT_STORAGE").then(|| "repo".to_string()),
            &CliOverrides::default(),
        )
        .unwrap();
        assert_eq!(c.storage, StorageMode::Repo);
    }

    #[test]
    fn storage_invalid_value_errors() {
        let mut c = Config::default();
        assert!(c.apply_toml_str("storage = \"cloud\"").is_err());
        let err = Config::from_layers(
            None,
            None,
            |k| (k == "CONTEXT_INIT_STORAGE").then(|| "cloud".to_string()),
            &CliOverrides::default(),
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("cloud"));
    }
}

#[cfg(test)]
mod origin_tests {
    use super::*;
    use std::collections::BTreeSet;

    fn layers(
        global: Option<&str>,
        project: Option<&str>,
        env: &[(&str, &str)],
        cli: &CliOverrides,
    ) -> Config {
        Config::from_layers(
            global,
            project,
            |k| {
                env.iter()
                    .find(|(name, _)| *name == k)
                    .map(|(_, v)| v.to_string())
            },
            cli,
        )
        .unwrap()
    }

    fn origin(cfg: &Config, key: &str) -> ConfigOrigin {
        cfg.key_origins().unwrap()[key]
    }

    #[test]
    fn hooks_config_defaults_to_hint() {
        let cfg = Config::default();
        for hook in [cfg.hooks.claude_code, cfg.hooks.antigravity] {
            assert_eq!(hook.guard, GuardMode::Hint);
            assert_eq!(hook.min_lines, 200);
        }
    }

    #[test]
    fn hooks_config_is_read_per_harness() {
        let cfg = layers(
            Some("[hooks.claude-code]\nguard = \"deny\"\nmin_lines = 300\n"),
            Some("[hooks.antigravity]\nguard = \"hint\"\n"),
            &[],
            &CliOverrides::default(),
        );
        assert_eq!(cfg.hooks.claude_code.guard, GuardMode::Deny);
        assert_eq!(cfg.hooks.claude_code.min_lines, 300);
        assert_eq!(cfg.hooks.antigravity.guard, GuardMode::Hint);
        assert_eq!(cfg.hooks.antigravity.min_lines, 200);
        assert_eq!(
            origin(&cfg, "hooks.claude-code.guard"),
            ConfigOrigin::Global
        );
        assert_eq!(
            origin(&cfg, "hooks.antigravity.guard"),
            ConfigOrigin::Project
        );
        assert_eq!(
            origin(&cfg, "hooks.antigravity.min_lines"),
            ConfigOrigin::Default
        );
    }

    #[test]
    fn hooks_config_rejects_unknown_fields_and_modes() {
        for file in [
            "[hooks.claude-code]\nguards = \"deny\"\n",
            "[hooks.codex]\nguard = \"deny\"\n",
            "[hooks.claude-code]\nguard = 5\n",
            "[hooks.claude-code]\nguard = \"block\"\n",
        ] {
            let parsed = Config::from_layers(Some(file), None, |_| None, &CliOverrides::default());
            assert!(parsed.is_err(), "{file}");
        }
    }

    #[test]
    fn a_section_of_a_newer_version_is_skipped_and_linted() {
        let cfg = layers(
            Some("language = \"g\"\n[future.agent]\nmode = \"x\"\n"),
            None,
            &[],
            &CliOverrides::default(),
        );
        assert_eq!(cfg.language, "g");
        let problems = cfg.lint();
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("[future]"), "{problems:?}");
    }

    #[test]
    fn a_misspelled_top_level_key_is_still_an_error() {
        let parsed = Config::from_layers(
            Some("languag = \"g\"\n"),
            None,
            |_| None,
            &CliOverrides::default(),
        );
        let error = format!("{:#}", parsed.unwrap_err());
        assert!(error.contains("languag"), "{error}");
    }

    #[test]
    fn each_layer_owns_and_overrides() {
        let cli = CliOverrides {
            language: Some("cli".to_string()),
            ..CliOverrides::default()
        };
        let none = CliOverrides::default();
        let env: &[(&str, &str)] = &[("CONTEXT_INIT_LANGUAGE", "env")];
        let cases = [
            (layers(None, None, &[], &none), ConfigOrigin::Default),
            (
                layers(Some("language = \"g\""), None, &[], &none),
                ConfigOrigin::Global,
            ),
            (
                layers(None, Some("language = \"p\""), &[], &none),
                ConfigOrigin::Project,
            ),
            (
                layers(
                    Some("language = \"g\""),
                    Some("language = \"p\""),
                    &[],
                    &none,
                ),
                ConfigOrigin::Project,
            ),
            (layers(None, None, env, &none), ConfigOrigin::Env),
            (
                layers(None, Some("language = \"p\""), env, &none),
                ConfigOrigin::Env,
            ),
            (layers(None, None, &[], &cli), ConfigOrigin::Cli),
            (layers(None, None, env, &cli), ConfigOrigin::Cli),
        ];
        for (i, (cfg, expected)) in cases.iter().enumerate() {
            assert_eq!(origin(cfg, "language"), *expected, "case {i}");
        }
    }

    #[test]
    fn value_equal_to_default_is_still_owned() {
        let cfg = layers(
            Some("language = \"ru\"\n[roles]\ninit = [\"none\"]\n"),
            None,
            &[],
            &CliOverrides::default(),
        );
        assert_eq!(origin(&cfg, "language"), ConfigOrigin::Global);
        assert_eq!(origin(&cfg, "roles.init"), ConfigOrigin::Global);
        assert_eq!(origin(&cfg, "roles.task"), ConfigOrigin::Default);
    }

    #[test]
    fn model_fields_from_two_files_and_timeout_alias() {
        let cfg = layers(
            Some("[models.local]\nkind = \"ollama\"\nmodel = \"a\"\n"),
            Some("[models.local]\ntimeout = 5\n"),
            &[],
            &CliOverrides::default(),
        );
        assert_eq!(origin(&cfg, "models.local.kind"), ConfigOrigin::Global);
        assert_eq!(origin(&cfg, "models.local.model"), ConfigOrigin::Global);
        assert_eq!(
            origin(&cfg, "models.local.timeout_ms"),
            ConfigOrigin::Project
        );
        assert!(!cfg.origins.contains_key("models.local.timeout"));
    }

    #[test]
    fn scope_belongs_to_the_layer_that_replaced_it() {
        let cfg = layers(
            Some("[scope]\nexclude = [\"a\"]\n"),
            Some("[scope]\ninclude = [\"b\"]\n"),
            &[],
            &CliOverrides::default(),
        );
        for key in ["scope.include", "scope.exclude", "scope.extensions"] {
            assert_eq!(origin(&cfg, key), ConfigOrigin::Project, "{key}");
        }
    }

    #[test]
    fn env_model_then_env_role() {
        let cfg = layers(
            None,
            Some("[roles]\ninit = [\"x\"]\n"),
            &[
                ("CONTEXT_INIT_MODEL", "a"),
                ("CONTEXT_INIT_ROLE_SEARCH", "b"),
            ],
            &CliOverrides::default(),
        );
        assert_eq!(cfg.roles.init, ["a"]);
        assert_eq!(cfg.roles.search, ["b"]);
        for key in ["roles.init", "roles.update", "roles.task", "roles.search"] {
            assert_eq!(origin(&cfg, key), ConfigOrigin::Env, "{key}");
        }
    }

    #[test]
    fn extra_file_is_above_env_and_below_cli() {
        let cli = CliOverrides {
            max_response_tokens: Some(100),
            ..CliOverrides::default()
        };
        let mut cfg = layers(None, None, &[("CONTEXT_INIT_LANGUAGE", "env")], &cli);
        cfg.apply_toml_str("language = \"x\"\nmax_response_tokens = 200\n")
            .unwrap();
        cfg.apply_cli_overrides(&cli).unwrap();
        assert_eq!(origin(&cfg, "language"), ConfigOrigin::Extra);
        assert_eq!(origin(&cfg, "max_response_tokens"), ConfigOrigin::Cli);
    }

    #[test]
    fn key_origins_covers_exactly_the_serialized_leaves() {
        fn leaves(prefix: &str, value: &toml::Value, out: &mut BTreeSet<String>) {
            match value {
                toml::Value::Table(table) => {
                    for (k, v) in table {
                        let key = if prefix.is_empty() {
                            k.clone()
                        } else {
                            format!("{prefix}.{k}")
                        };
                        leaves(&key, v, out);
                    }
                }
                _ => {
                    out.insert(prefix.to_string());
                }
            }
        }
        let cfg = layers(
            Some("[models.local]\nkind = \"ollama\"\n[integrations]\nstow = true\n"),
            None,
            &[],
            &CliOverrides::default(),
        );
        let mut expected = BTreeSet::new();
        leaves("", &toml::Value::try_from(&cfg).unwrap(), &mut expected);
        let actual: BTreeSet<String> = cfg.key_origins().unwrap().into_keys().collect();
        assert_eq!(actual, expected);
        assert!(!cfg.origins.contains_key("integrations.stow"));
    }

    #[test]
    fn legacy_mise_key_loads_and_has_no_origin() {
        for value in [true, false] {
            let file = format!("[integrations]\nmise = {value}\n");
            let cfg = layers(Some(&file), None, &[], &CliOverrides::default());
            assert!(!cfg.key_origins().unwrap().contains_key("integrations.mise"));
        }
    }

    #[test]
    fn origin_labels() {
        let labels: Vec<&str> = [
            ConfigOrigin::Default,
            ConfigOrigin::Global,
            ConfigOrigin::Project,
            ConfigOrigin::Env,
            ConfigOrigin::Extra,
            ConfigOrigin::Cli,
        ]
        .iter()
        .map(|o| o.as_str())
        .collect();
        assert_eq!(
            labels,
            ["default", "global", "project", "env", "--config", "cli"]
        );
        assert_eq!(
            serde_json::to_value(ConfigOrigin::Extra).unwrap(),
            "--config"
        );
    }

    #[test]
    fn llm_disabled_roles_reads_the_head_of_the_chain() {
        assert_eq!(Config::default().llm_disabled_roles().len(), 4);
        for (chain, disabled) in [
            (vec!["none", "local"], true),
            (vec!["local", "none"], false),
            (vec![" None "], true),
            (vec![], true),
            (vec![" ", "local"], false),
        ] {
            let mut cfg = Config::default();
            cfg.roles.set_all("local");
            cfg.roles.search = chain.iter().map(ToString::to_string).collect();
            let expected: &[RoleKind] = if disabled { &[RoleKind::Search] } else { &[] };
            assert_eq!(cfg.llm_disabled_roles(), expected, "{chain:?}");
        }
    }
}
