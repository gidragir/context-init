//! MCP tool execution handlers with token budgeting, Git staleness validation, and telemetry (D14, D19, D21, D29).

use anyhow::{bail, Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ci_core::analysis::cache::{AnalyzedFileCache, DiskMetricsCache};
use ci_core::analysis::detector;
use ci_core::analysis::generator::{self, SummaryUpdate};
use ci_core::analysis::pack::{
    pack_subsystem_with, CompressOptions, PackMode, PackRequest, PackStyle, PackedSubsystems,
};
use ci_core::analysis::recover::card_in_conflict;
use ci_core::analysis::resolve_knowledge_dir;
use ci_core::analysis::scan::{render_scan_markdown, scan_project_with, ScanOptions};
use ci_core::analysis::task::{build_task_digest, TaskDigestRequest};
use ci_core::analysis::workspace::{
    analyze_workspace_with, render_workspace_l0, WorkspaceKbStatus,
};
use ci_core::config::ROLE_NONE;
use ci_core::config::{CliOverrides, Config, StorageMode, StoragePaths};
use ci_core::git::{check_card_staleness, GitBackend, SystemGitBackend};
use ci_core::openviking::OkfCard;
use ci_core::search::{Bm25Retriever, SearchHit};
use ci_core::storage::{
    compute_project_id, safe_join, subsystem_card_path, subsystem_tokens, L0Index, SubsystemInfo,
    MERGE_CONFLICT_HINT,
};
use ci_core::telemetry::{
    record_feedback, FeedbackSignal, Recorder, TelemetryEvent, TelemetryScope, TelemetrySignal,
    TelemetrySink,
};
use ci_core::SummarySource;
use ci_llm::enrich::{cli_outcome_message, EnrichOutcome};
use ci_llm::providers::validate_agent_submission;
use ci_llm::{AgentWorkPackage, LlmRequest, RoleName, RoleRouter};

use crate::pipeline::{self, PipelineOptions};

use crate::pagination::{
    compute_query_hash, count_tokens, decode_cursor, paginate_content, paginate_content_with,
    paginate_lines, PaginatedOutput, PaginationMeta,
};
use crate::tools::*;

/// `pack all` is refused when the packed project exceeds this many response pages (D19).
pub const PACK_ALL_MAX_PAGES: usize = 5;

/// Context bundle describing a dynamically resolved project root and its knowledge store (D21).
#[derive(Debug, Clone)]
pub struct ResolvedProject {
    /// Canonical filesystem root of the project.
    pub root: PathBuf,
    /// Loaded configuration layers for this project.
    pub config: Config,
    /// Normalized project identifier.
    pub project_id: String,
    /// Resolved storage paths hierarchy.
    pub storage_paths: StoragePaths,
    /// Active knowledge base directory, chosen by `config.storage`.
    pub knowledge_dir: PathBuf,
    /// Configured storage mode (`config.storage`).
    pub storage: StorageMode,
}

impl ResolvedProject {
    /// Loads the project context for `root`, resolving configuration and storage paths.
    pub fn load(root: PathBuf) -> Result<Self> {
        let canonical_root = fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
        let config =
            Config::load(Some(&canonical_root), &CliOverrides::default()).unwrap_or_default();
        Ok(Self::with_config(canonical_root, config))
    }

    /// Strict variant for the CLI: configuration errors are returned, CLI overrides and an
    /// optional extra config file (`--config`, applied above project/global files) are honored.
    pub fn load_with(
        root: PathBuf,
        cli: &CliOverrides,
        extra_config: Option<&Path>,
    ) -> Result<Self> {
        let canonical_root = fs::canonicalize(&root)
            .with_context(|| format!("Project path {:?} does not exist", root))?;
        let mut config = Config::load(Some(&canonical_root), cli)?;
        if let Some(extra) = extra_config {
            let text = fs::read_to_string(extra)
                .with_context(|| format!("Failed to read config file {:?}", extra))?;
            config.apply_toml_str(&text)?;
            config.apply_cli_overrides(cli)?;
            config.loaded_sources.push(extra.to_path_buf());
        }
        Ok(Self::with_config(canonical_root, config))
    }

    fn with_config(canonical_root: PathBuf, config: Config) -> Self {
        let git_backend = SystemGitBackend::new();
        let remote = git_backend.remote_url(&canonical_root).ok().flatten();
        let project_id = compute_project_id(&canonical_root, remote.as_deref());

        let storage_paths = StoragePaths::resolve(Some(&canonical_root));
        let storage = config.storage;
        let central_kb = storage_paths.project_knowledge_dir(&project_id);
        let knowledge_dir = resolve_knowledge_dir(&canonical_root, storage, &central_kb);

        Self {
            root: canonical_root,
            config,
            project_id,
            storage_paths,
            knowledge_dir,
            storage,
        }
    }

    /// Telemetry recorder for this project: writes only when the project's own
    /// `telemetry.enabled` is set and a sink is available; otherwise a no-op recorder.
    pub fn recorder(&self, sink: Option<Arc<dyn TelemetrySink>>) -> Recorder {
        if self.config.telemetry.enabled {
            Recorder::new(sink, Some(self.project_id.clone()))
        } else {
            Recorder::disabled()
        }
    }

    /// Knowledge dir the project would use under `mode`.
    pub fn knowledge_dir_for(&self, mode: StorageMode) -> PathBuf {
        resolve_knowledge_dir(
            &self.root,
            mode,
            &self.storage_paths.project_knowledge_dir(&self.project_id),
        )
    }

    /// Loads the `L0Index` from the active knowledge base.
    pub fn load_l0_index(&self) -> Result<L0Index> {
        let index_path = self.knowledge_dir.join("L0_index.json");
        if !index_path.is_file() {
            let mut msg = format!(
                "Knowledge base not found at {:?}. Run context_init first.",
                index_path
            );
            if let Some(hint) = pipeline::storage_mismatch_hint(self) {
                msg.push('\n');
                msg.push_str(&hint);
            }
            bail!(msg);
        }
        L0Index::load_from_file(&index_path)
    }

    /// The subsystem's L1 card inside the knowledge dir: `l1_path`, else `subsystems/<id>.md`.
    /// Index paths that would leave the knowledge dir are ignored.
    pub fn card_file(&self, subsystem: &SubsystemInfo) -> Option<PathBuf> {
        let norm_l1 = subsystem.l1_path.replace('\\', "/");
        safe_join(&self.knowledge_dir, &norm_l1)
            .filter(|p| p.is_file())
            .or_else(|| {
                subsystem_card_path(&self.knowledge_dir, &subsystem.id)
                    .ok()
                    .filter(|p| p.is_file())
            })
    }

    /// `git diff --stat` of the subsystem's directory since the commit its card recorded,
    /// when Git can tell; shown next to a stale card to say what changed.
    pub fn stale_diff_stat(&self, subsystem: &SubsystemInfo) -> Option<String> {
        let path = self.card_file(subsystem)?;
        let content = fs::read_to_string(path).ok()?;
        let card = OkfCard::parse(&content).ok()?;
        let report = check_card_staleness(&SystemGitBackend::new(), &self.root, &card).ok()?;
        (report.stale && !report.diff_stat.trim().is_empty()).then_some(report.diff_stat)
    }

    /// Ids of the stale subsystems (see [`pipeline::stale_subsystem_ids`]); a failed
    /// detection reports nothing stale, as an unreadable card always did.
    pub fn stale_ids(&self) -> std::collections::BTreeSet<String> {
        pipeline::stale_subsystem_ids(self).unwrap_or_default()
    }
}

impl ResolvedProject {
    /// Token/line metrics of the project's files backed by the persistent metrics cache in
    /// `StoragePaths::cache_dir` (outside the repository): unchanged files are not re-read.
    /// Call [`AnalyzedFileCache::save`] once done.
    pub fn metrics_cache(&self) -> AnalyzedFileCache {
        AnalyzedFileCache::with_disk(
            &self.root,
            DiskMetricsCache::for_storage(&self.storage_paths, &self.root),
        )
    }
}

/// Live source tokens of the listed subsystems. `SubsystemInfo::tokens` is not persisted, so it
/// is filled from the current sources (through `cache`) for these ids only, then summed by the
/// storage helper.
fn live_source_tokens(cache: &AnalyzedFileCache, index: &L0Index, ids: &[&str]) -> usize {
    let hydrated = L0Index {
        subsystems: index
            .subsystems
            .iter()
            .filter(|s| ids.contains(&s.id.as_str()))
            .cloned()
            .map(|mut s| {
                s.tokens = ci_core::analysis::subsystems::subsystem_tokens_cached(cache, &s);
                s
            })
            .collect(),
        ..L0Index::default()
    };
    subsystem_tokens(&hydrated, ids)
}

/// [`live_source_tokens`] through a fresh project metrics cache, saved afterwards.
fn project_source_tokens(project: &ResolvedProject, index: &L0Index, ids: &[&str]) -> usize {
    let cache = project.metrics_cache();
    let total = live_source_tokens(&cache, index, ids);
    let _ = cache.save();
    total
}

/// Records the efficiency signal of one paginated reply (no-op when telemetry is inactive).
fn record_page(
    tel: &TelemetryScope,
    tool: &str,
    source_tokens: usize,
    empty_search: bool,
    cursor: Option<&str>,
    page: &PaginatedOutput,
) {
    let hops = cursor.and_then(decode_cursor).map(|c| c.page).unwrap_or(0);
    tel.efficiency(
        tool,
        source_tokens,
        &page.rendered,
        page.truncated,
        hops,
        page.stale,
        empty_search,
    );
}

/// Number of search results returned by default.
pub const DEFAULT_SEARCH_TOP_K: usize = 10;

/// Asks the `search` role to order the candidate ids; `None` when the role is unavailable
/// or its reply is not a usable `{"ranked_ids": [...]}`.
fn rerank_with_llm(router: &RoleRouter, query: &str, hits: &[SearchHit]) -> Option<Vec<String>> {
    let facts = hits
        .iter()
        .map(|h| format!("- {}: {} — {}", h.subsystem_id, h.name, h.summary))
        .collect::<Vec<_>>()
        .join("\n");
    let prompt = format!(
        "Search query: {query}\n\nCandidates:\n{facts}\n\nReturn JSON {{\"ranked_ids\": [candidate ids, most relevant first]}}."
    );
    let req = LlmRequest::new(RoleName::Search, prompt);
    let resp = router.complete_role(&req, None).ok()??;
    let start = resp.content.find('{')?;
    let end = resp.content.rfind('}')?;
    let value: serde_json::Value = serde_json::from_str(&resp.content[start..=end]).ok()?;
    let ids: Vec<String> = value
        .get("ranked_ids")?
        .as_array()?
        .iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .filter(|id| hits.iter().any(|h| &h.subsystem_id == id))
        .collect();
    (!ids.is_empty()).then_some(ids)
}

/// Reply of a handler that may hand an agent work package to the server.
#[derive(Debug, Clone)]
pub struct HandlerReply {
    /// Paginated text returned to the MCP client.
    pub text: String,
    /// Work package the server must register for a later `context_submit`.
    pub pending_package: Option<AgentWorkPackage>,
}

/// Reply of `context_submit`.
#[derive(Debug, Clone)]
pub struct SubmitReply {
    /// Paginated `SubmitResult` JSON returned to the MCP client.
    pub text: String,
    /// Whether the submission was applied; an accepted package is consumed.
    pub accepted: bool,
}

/// Core handler implementations for MCP tools.
pub struct ContextHandler;

/// Parameters of [`ContextHandler::pack`].
#[derive(Debug, Clone, Copy)]
pub struct PackHandlerParams<'a> {
    pub subsystem_id: &'a str,
    pub compress: bool,
    pub style: &'a str,
    pub mode: Option<&'a str>,
    pub files: &'a [String],
    pub symbols: &'a [String],
    pub cursor: Option<&'a str>,
}

impl ContextHandler {
    /// Handler for `context_check`.
    pub fn check_drift(project: &ResolvedProject, cursor: Option<&str>) -> Result<String> {
        let report = pipeline::run_check(project)?;
        let message = report.compact_line();
        let pipeline::FullDriftReport {
            has_drift,
            missing_in_fs,
            untracked_in_knowledge,
            up_to_date_count,
            git_stale,
            stale_subsystems,
            format_issues,
            skipped_untracked: _,
        } = report;

        let result = McpCheckResult {
            has_drift,
            missing_in_fs,
            untracked_in_knowledge,
            up_to_date_count,
            git_stale,
            stale_subsystems,
            format_issues,
            message,
        };

        let json_text = serde_json::to_string_pretty(&result)?;
        let paginated = paginate_content(
            &json_text,
            cursor,
            project.config.max_response_tokens,
            git_stale,
        );
        Ok(paginated.rendered)
    }

    /// The L0 entries with live token counts, and whether any of them is stale.
    pub fn subsystem_summaries(
        project: &ResolvedProject,
    ) -> Result<(Vec<L0SubsystemSummary>, bool)> {
        let index = project.load_l0_index()?;
        let stale_ids = project.stale_ids();
        let cache = project.metrics_cache();
        let mut any_stale = false;
        let mut summaries = Vec::with_capacity(index.subsystems.len());
        for sub in &index.subsystems {
            let is_stale = stale_ids.contains(&sub.id);
            if is_stale {
                any_stale = true;
            }
            let tokens = ci_core::analysis::subsystems::subsystem_tokens_cached(&cache, sub);
            summaries.push(L0SubsystemSummary {
                id: sub.id.clone(),
                name: sub.name.clone(),
                parent: sub.parent.clone(),
                summary: sub.summary.clone(),
                tags: sub.tags.clone(),
                file_count: sub.files.len(),
                tokens,
                stale: is_stale,
                needs_review: sub.needs_review,
            });
        }
        // Best effort: an unwritable cache dir only costs the next call its warm start.
        let _ = cache.save();
        Ok((summaries, any_stale))
    }

    /// Handler for `context_get_subsystems`.
    pub fn get_subsystems(
        project: &ResolvedProject,
        cursor: Option<&str>,
        tel: &TelemetryScope,
    ) -> Result<String> {
        let (summaries, any_stale) = Self::subsystem_summaries(project)?;

        let json_text = if summaries.is_empty() {
            "[]".to_string()
        } else {
            let mut buf = String::from("[\n");
            for (idx, entry) in summaries.iter().enumerate() {
                buf.push_str("  ");
                buf.push_str(&serde_json::to_string(entry)?);
                if idx + 1 < summaries.len() {
                    buf.push(',');
                }
                buf.push('\n');
            }
            buf.push(']');
            buf
        };

        let paginated = paginate_content(
            &json_text,
            cursor,
            project.config.max_response_tokens,
            any_stale,
        );
        if tel.is_active() {
            // The listing already holds every subsystem's live tokens.
            let source: usize = summaries.iter().map(|s| s.tokens).sum();
            record_page(
                tel,
                "context_get_subsystems",
                source,
                false,
                cursor,
                &paginated,
            );
        }
        Ok(paginated.rendered)
    }

    /// Handler for `context_get_subsystem`.
    pub fn get_subsystem(
        project: &ResolvedProject,
        subsystem_id: &str,
        cursor: Option<&str>,
        tel: &TelemetryScope,
    ) -> Result<String> {
        let index = project.load_l0_index()?;
        let clean_id = subsystem_id
            .trim()
            .trim_start_matches("subsystems/")
            .trim_start_matches("subsystems\\")
            .trim_end_matches(".md");

        let matched = index.subsystems.iter().find(|s| {
            s.id.eq_ignore_ascii_case(subsystem_id)
                || s.name.eq_ignore_ascii_case(subsystem_id)
                || s.id.eq_ignore_ascii_case(clean_id)
                || s.name.eq_ignore_ascii_case(clean_id)
        });

        let Some(sub) = matched else {
            // Metadata objects have no L1 card: describe them lazily (L2, D8).
            if let Some(card) = ci_core::analysis::lang::mdo::find_object_card(
                &project.root,
                &project.config.scope,
                clean_id,
            )? {
                let paginated =
                    paginate_content(&card, cursor, project.config.max_response_tokens, false);
                record_page(tel, "context_get_subsystem", 0, false, cursor, &paginated);
                return Ok(paginated.rendered);
            }
            let available: Vec<&str> = index.subsystems.iter().map(|s| s.id.as_str()).collect();
            bail!(
                "Subsystem '{}' not found in L0 index. Available subsystems: {}",
                subsystem_id,
                available.join(", ")
            );
        };

        let mut stale = project.stale_ids().contains(&sub.id);
        let mut diff_stat = stale.then(|| project.stale_diff_stat(sub)).flatten();
        if stale && project.config.auto_refresh {
            // Lazy refresh (D2): apply the deterministic update; a failure leaves the card
            // reported as stale. Content that is current is never rewritten, so there is
            // nothing to re-check after a successful refresh.
            if pipeline::refresh_stale_card(project).is_ok() {
                (stale, diff_stat) = (false, None);
            }
        }
        let cache = project.metrics_cache();

        // An MCP client is told the tool call; the card file keeps the CLI command.
        let cli = generator::toc_cli_command(&sub.id);
        let mcp = format!(
            "`context_pack` with `subsystem_id=\"{}\"`, `mode=\"toc\"`",
            sub.id
        );

        // Try reading markdown card file (provenance frontmatter is for tooling, not for agents)
        let mut card_content = if let Some(card) = project.card_file(sub) {
            let text = fs::read_to_string(&card)?;
            let body = match OkfCard::parse(&text) {
                Ok(parsed) => parsed.body,
                Err(_) => text,
            };
            // Only the generated line: the same command in the author's own text stays.
            body.split_inclusive('\n')
                .map(|line| {
                    if line.starts_with(generator::KEY_FILES_HINT) {
                        line.replace(&cli, &mcp)
                    } else {
                        line.to_string()
                    }
                })
                .collect()
        } else {
            // Synthesize compact L1 card from L0 metadata
            let tokens = ci_core::analysis::subsystems::subsystem_tokens_cached(&cache, sub);
            let mut card = format!(
                "# Subsystem: {} (L1)\n\n> **ID:** `{}`\n> **Tags:** {} | **Tokens:** ~{} BPE\n\n## Summary\n{}\n\n",
                sub.name,
                sub.id,
                sub.tags.join(", "),
                tokens,
                sub.summary
            );
            if !sub.entrypoints.is_empty() {
                card.push_str("## Entrypoints\n");
                for ep in &sub.entrypoints {
                    card.push_str(&format!("- `{}`\n", ep));
                }
                card.push('\n');
            }
            if !sub.key_files.is_empty() {
                card.push_str("## Key Files\n");
                for kf in &sub.key_files {
                    card.push_str(&format!("- `{}`\n", kf));
                }
                card.push('\n');
            }
            if sub.files.len() > sub.key_files.len() {
                card.push_str(&format!(
                    "{} more files: {mcp}\n\n",
                    sub.files.len() - sub.key_files.len()
                ));
            }
            card
        };
        if card_in_conflict(&project.root, &project.knowledge_dir, &sub.id) {
            card_content = format!("> {MERGE_CONFLICT_HINT}\n\n{card_content}");
        }

        if stale {
            if let Some(diff) = diff_stat {
                card_content.push_str(&format!(
                    "\n\n## Git Staleness (diff --stat)\n```text\n{}\n```\n",
                    diff.trim()
                ));
            }
        }

        let paginated = paginate_content(
            &card_content,
            cursor,
            project.config.max_response_tokens,
            stale,
        );
        if tel.is_active() {
            let source = live_source_tokens(&cache, &index, &[sub.id.as_str()]);
            record_page(
                tel,
                "context_get_subsystem",
                source,
                false,
                cursor,
                &paginated,
            );
        }
        // One write per call: best effort, an unwritable cache dir only costs the warm start.
        let _ = cache.save();
        Ok(paginated.rendered)
    }

    /// Handler for `context_pack`.
    pub fn pack(
        project: &ResolvedProject,
        req: &PackHandlerParams<'_>,
        tel: &TelemetryScope,
    ) -> Result<String> {
        let subsystem_id = req.subsystem_id;
        let cursor = req.cursor;
        let style = PackStyle::try_parse(req.style)?;
        let mode = match req.mode {
            Some(m) => PackMode::try_parse(m)?,
            None if req.compress => PackMode::Compressed,
            None => PackMode::Full,
        };
        let index = project.load_l0_index()?;
        let mut pack_req = PackRequest::new(&project.root, subsystem_id);
        pack_req.files = req.files;
        pack_req.symbols = req.symbols;
        pack_req.mode = mode;
        pack_req.style = style;
        pack_req.options = CompressOptions::for_style_and_mode(style, mode);
        // Filtering happens inside `pack_subsystem_with`, i.e. before the PACK_ALL_MAX_PAGES check.
        let PackedSubsystems {
            content: packed_content,
            files: packed_files,
            subsystems: matched_subs,
        } = pack_subsystem_with(&project.root, &project.knowledge_dir, &index, &pack_req)?;

        let budget = project.config.max_response_tokens;
        let source_tokens = if tel.is_active() {
            let ids: Vec<&str> = matched_subs.iter().map(|s| s.id.as_str()).collect();
            project_source_tokens(project, &index, &ids)
        } else {
            0
        };
        if subsystem_id.eq_ignore_ascii_case("all")
            && count_tokens(&packed_content) > PACK_ALL_MAX_PAGES.saturating_mul(budget)
        {
            let ids: Vec<&str> = index.subsystems.iter().map(|s| s.id.as_str()).collect();
            let refusal = format!(
                "Refusing pack all: the packed project exceeds {PACK_ALL_MAX_PAGES} pages of {budget} tokens (D19). \
                 Pack per subsystem instead with context_pack(subsystem_id=<id>). Subsystems: {}",
                ids.join(", ")
            );
            let paginated = paginate_content(&refusal, cursor, budget, false);
            record_page(
                tel,
                "context_pack",
                source_tokens,
                false,
                cursor,
                &paginated,
            );
            return Ok(paginated.rendered);
        }

        let stale_ids = project.stale_ids();
        let any_stale = matched_subs.iter().any(|s| stale_ids.contains(&s.id));

        let sections = packed_files;
        let hash_parts = [
            subsystem_id,
            &format!("{mode:?}"),
            &format!("{style:?}"),
            &req.files.join("\u{1f}"),
            &req.symbols.join("\u{1f}"),
        ];
        let query_hash = compute_query_hash(&hash_parts, &packed_content);
        let meta = PaginationMeta {
            query_hash: Some(query_hash),
            remaining_sections: &sections,
        };
        let paginated = paginate_content_with(
            &packed_content,
            cursor,
            project.config.max_response_tokens,
            any_stale,
            &meta,
        )
        .map_err(|e| anyhow::Error::new(rmcp::ErrorData::invalid_params(e, None)))?;
        record_page(
            tel,
            "context_pack",
            source_tokens,
            false,
            cursor,
            &paginated,
        );
        Ok(paginated.rendered)
    }

    /// Applies a validated agent submission to the whole knowledge base.
    ///
    /// Only the `{"subsystems": [{id, name, summary, tags}]}` form is accepted. The project is
    /// re-analyzed deterministically (at the package's depth) and the summaries are merged via
    /// [`generator::apply_summaries`] with `agent` provenance and the package's model alias, which
    /// re-renders the affected cards, `L0_index.md`, `L0_index.json` and (with
    /// `touch_agents_md`) `AGENTS.md`. The call is all-or-nothing: an invalid or unknown id, or a
    /// failed analysis, leaves every file untouched. File lists are never taken from
    /// submissions: they come from the detector only. Returns the number of subsystems updated.
    fn persist_submission(
        project: &ResolvedProject,
        pkg: &AgentWorkPackage,
        payload: &serde_json::Value,
    ) -> Result<usize> {
        let kd = &project.knowledge_dir;
        let items = payload
            .get("subsystems")
            .and_then(serde_json::Value::as_array)
            .context(
                "Submission must have the form {\"subsystems\": [{\"id\", \"name\", \"summary\", \"tags\"}]}; \
                 single cards with `body` are not accepted",
            )?;
        let str_field = |v: &serde_json::Value, key: &str| {
            v.get(key)
                .and_then(serde_json::Value::as_str)
                .map(ToOwned::to_owned)
        };

        let mut updates = Vec::with_capacity(items.len());
        for item in items {
            let id = str_field(item, "id").unwrap_or_default();
            // Rejects traversal and absolute ids with an explicit error before any analysis.
            subsystem_card_path(kd, &id)?;
            let summary = str_field(item, "summary")
                .filter(|s| !s.trim().is_empty())
                .with_context(|| format!("Subsystem '{id}': summary must not be empty"))?;
            updates.push(SummaryUpdate {
                name: str_field(item, "name").filter(|n| !n.trim().is_empty()),
                // An empty list keeps the existing tags, as in LLM enrichment.
                tags: item
                    .get("tags")
                    .and_then(|t| serde_json::from_value::<Vec<String>>(t.clone()).ok())
                    .filter(|t| !t.is_empty()),
                id,
                summary,
            });
        }

        let analysis = pipeline::detect(project, pkg.deep)
            .context("Re-analysis of the project failed; the knowledge base is unchanged")?;
        let model = (!pkg.alias.is_empty()).then_some(pkg.alias.as_str());
        // Refresh AGENTS.md when the originating init/update wrote it, or the project asks to.
        let agents_md =
            (pkg.agents_md || project.config.touch_agents_md).then_some(project.storage);
        generator::apply_summaries(
            &analysis,
            kd,
            &updates,
            SummarySource::Agent,
            model,
            agents_md,
        )
    }

    /// Handler for `context_submit` (D14, D29, R4). `accepted` tells the server whether the
    /// package was consumed (packages are single-use).
    pub fn submit(
        project: &ResolvedProject,
        package_id: &str,
        work_package: Option<&AgentWorkPackage>,
        submission: &serde_json::Value,
    ) -> Result<SubmitReply> {
        let result = Self::submit_result(project, package_id, work_package, submission);
        let json_text = serde_json::to_string_pretty(&result)?;
        Ok(SubmitReply {
            text: paginate_content(&json_text, None, project.config.max_response_tokens, false)
                .rendered,
            accepted: result.valid,
        })
    }

    fn submit_result(
        project: &ResolvedProject,
        package_id: &str,
        work_package: Option<&AgentWorkPackage>,
        submission: &serde_json::Value,
    ) -> SubmitResult {
        let rejected = |role: String, errors: Vec<String>, message: &str| SubmitResult {
            valid: false,
            package_id: package_id.to_string(),
            role,
            errors,
            message: message.to_string(),
        };
        let Some(pkg) = work_package else {
            return rejected(
                String::new(),
                vec![format!(
                    "Unknown package_id '{package_id}': request a work package via context_init/context_update first"
                )],
                "Agent submission rejected: unknown work package.",
            );
        };
        if pkg.project_root.as_deref() != Some(project.root.as_path()) {
            let issued_for = pkg
                .project_root
                .as_ref()
                .map_or_else(|| "no project".to_string(), |r| r.display().to_string());
            return rejected(
                pkg.role.to_string(),
                vec![format!(
                    "Work package '{package_id}' was issued for {issued_for}, not for {}",
                    project.root.display()
                )],
                "Agent submission rejected: the work package belongs to another project.",
            );
        }

        let validated = match validate_agent_submission(pkg, submission) {
            Ok(validated) => validated,
            Err(e) => {
                let mut errors = Vec::new();
                for cause in e.chain() {
                    let s = cause.to_string();
                    if !errors.contains(&s) {
                        errors.push(s);
                    }
                }
                return rejected(
                    pkg.role.to_string(),
                    errors,
                    "Agent submission rejected: JSON schema validation failed.",
                );
            }
        };
        if let Err(e) = Self::persist_submission(project, pkg, &validated.payload) {
            return rejected(
                validated.role.to_string(),
                e.chain().map(|c| c.to_string()).collect(),
                "Agent submission rejected: it could not be persisted.",
            );
        }
        SubmitResult {
            valid: true,
            package_id: validated.package_id,
            role: validated.role.to_string(),
            errors: Vec::new(),
            message: "Agent submission successfully validated and accepted.".to_string(),
        }
    }

    /// Handler for `context_feedback` (D29, R4).
    pub fn feedback(
        project: &ResolvedProject,
        tool: &str,
        verdict: &str,
        note: Option<&str>,
        telemetry_sink: Option<&dyn TelemetrySink>,
    ) -> Result<String> {
        let signal = FeedbackSignal {
            tool: tool.to_string(),
            verdict: verdict.to_string(),
            note: note.map(|n| n.to_string()),
        };

        let recorded = match telemetry_sink {
            Some(sink) => {
                let event =
                    TelemetryEvent::new(&project.project_id, TelemetrySignal::Feedback(signal));
                sink.is_enabled() && sink.record(&event).is_ok()
            }
            None => record_feedback(
                &project.config,
                &project.storage_paths,
                &project.project_id,
                signal,
            )
            .unwrap_or(false),
        };

        let result = FeedbackResult {
            status: "ok".to_string(),
            tool: tool.to_string(),
            verdict: verdict.to_string(),
            recorded,
        };

        let json_text = serde_json::to_string_pretty(&result)?;
        let paginated =
            paginate_content(&json_text, None, project.config.max_response_tokens, false);
        Ok(paginated.rendered)
    }

    /// Handler for `context_scan` (D9).
    pub fn scan(
        project: &ResolvedProject,
        cursor: Option<&str>,
        opts: &ScanOptions,
    ) -> Result<String> {
        let report = scan_project_with(&project.root, &project.config.scope, opts)?;
        let scan_out = render_scan_markdown(&project.project_id, &project.root, &report);
        let paginated =
            paginate_content(&scan_out, cursor, project.config.max_response_tokens, false);
        Ok(paginated.rendered)
    }

    /// Handler for `context_workspace` (D6): the L0 map of a directory of Git repositories.
    pub fn workspace(
        root: &Path,
        explicit_paths: Option<&[PathBuf]>,
        max_tokens: usize,
        cursor: Option<&str>,
    ) -> Result<String> {
        let inspect_kb = |p: &Path| -> WorkspaceKbStatus { Self::inspect_workspace_kb(p) };
        let report =
            analyze_workspace_with(root, explicit_paths, &SystemGitBackend::new(), &inspect_kb)?;
        let md = render_workspace_l0(&report);
        Ok(paginate_content(&md, cursor, max_tokens, false).rendered)
    }

    fn inspect_workspace_kb(p: &Path) -> WorkspaceKbStatus {
        if !p.exists() {
            return WorkspaceKbStatus::MissingPath;
        }
        let kd = p.join(".context-init/knowledge");
        let l0_json = kd.join("L0_index.json");
        if l0_json.is_file() {
            let index = L0Index::load_from_file(&l0_json).ok();
            let subsystems = index.as_ref().map_or(0, |i| i.subsystems.len());
            if let Ok(analysis) = detector::analyze_project_with_cache(
                p,
                &detector::AnalyzeOptions {
                    deep: false,
                    with_rtk: false,
                    split_threshold_tokens: 15_000,
                    scope: Default::default(),
                    tracked_only: true,
                },
                Some(&StoragePaths::resolve(Some(p)).cache_dir),
            ) {
                if let Ok(audit_report) = generator::audit(&analysis, &kd) {
                    let has_drift = !audit_report.missing_in_fs.is_empty()
                        || !audit_report.untracked_in_knowledge.is_empty()
                        || !audit_report.format_issues.is_empty();
                    if has_drift {
                        return WorkspaceKbStatus::Drift {
                            subsystems,
                            missing: audit_report.missing_in_fs.len(),
                            untracked: audit_report.untracked_in_knowledge.len(),
                            git_stale: false,
                        };
                    }
                }
            }
            return WorkspaceKbStatus::Ok { subsystems };
        }
        if p.join(".agents/knowledge/L0_index.json").is_file() {
            return WorkspaceKbStatus::LegacyAgentsDir;
        }
        WorkspaceKbStatus::Uninitialized
    }

    /// Handler for `context_init` (pipeline in [`crate::pipeline::run_init`]).
    pub fn init(
        project: &ResolvedProject,
        params: &McpInitParams,
        router: &RoleRouter,
    ) -> Result<HandlerReply> {
        let opts = PipelineOptions {
            deep: params.deep.unwrap_or(false),
            force: params.force.unwrap_or(false),
            dry_run: false,
            with_agents_md: params.with_agents_md.unwrap_or(true),
            prune: false,
            model_override: params.model.as_deref(),
        };
        let hint = pipeline::storage_mismatch_hint(project);
        let out = pipeline::run_init(project, router, &opts)?;
        let mut text = format!(
            "Knowledge base initialized at {} ({} subsystems).",
            out.knowledge_dir.display(),
            out.subsystems.len()
        );
        if let Some(hint) = hint {
            text.push_str(&format!("\n{hint}"));
        }
        Ok(Self::finish_reply(project, text, out.enrich))
    }

    /// Handler for `context_update` (pipeline in [`crate::pipeline::run_update`]).
    pub fn update(
        project: &ResolvedProject,
        params: &McpUpdateParams,
        router: &RoleRouter,
    ) -> Result<HandlerReply> {
        let opts = PipelineOptions {
            deep: params.deep.unwrap_or(false),
            prune: params.prune.unwrap_or(false),
            with_agents_md: project.config.touch_agents_md,
            model_override: params.model.as_deref(),
            ..PipelineOptions::default()
        };
        let hint = pipeline::storage_mismatch_hint(project);
        let out = pipeline::run_update(project, router, &opts)?;
        let prune_detail = if out.pruned_ids.is_empty() {
            String::new()
        } else {
            format!(" (no longer detected: [{}])", out.pruned_ids.join(","))
        };
        let mut text = format!(
            "Knowledge base updated at {}: {} added, {} refreshed, {} pruned{}.",
            out.knowledge_dir.display(),
            out.added,
            out.updated,
            out.pruned,
            prune_detail
        );
        if let Some(hint) = hint {
            text.push_str(&format!("\n{hint}"));
        }
        for line in &out.recovery {
            text.push_str(&format!("\n{line}"));
        }
        if out.nothing_to_enrich {
            text.push_str("\nОбогащение не требуется: изменений нет.");
        }
        Ok(Self::finish_reply(project, text, out.enrich))
    }

    /// Appends the enrichment result (and an agent work package, if any) and paginates.
    fn finish_reply(
        project: &ResolvedProject,
        mut text: String,
        outcome: EnrichOutcome,
    ) -> HandlerReply {
        let pending_package = match outcome {
            EnrichOutcome::PendingAgent(pkg) => {
                text.push_str(&format!(
                    "\n\nAgent work package — improve the subsystem summaries and answer with \
                     context_submit(package_id, submission).\npackage_id: {}\ninstruction: {}\njson_schema: {}\nfacts: {}",
                    pkg.package_id, pkg.instruction, pkg.json_schema, pkg.facts
                ));
                Some(*pkg)
            }
            other => {
                if let Some(msg) = cli_outcome_message(&other) {
                    text.push_str(&format!("\n{msg}"));
                }
                None
            }
        };
        HandlerReply {
            text: paginate_content(&text, None, project.config.max_response_tokens, false).rendered,
            pending_package,
        }
    }

    /// Handler for `context_task` (D4, D5): L1 digest, or the L2 hunk of `target`.
    pub fn task(
        project: &ResolvedProject,
        paths: Option<&[String]>,
        base_ref: Option<&str>,
        target: Option<&str>,
        cursor: Option<&str>,
        tel: &TelemetryScope,
    ) -> Result<String> {
        let index = project.load_l0_index().ok();
        let digest = build_task_digest(
            &project.root,
            &SystemGitBackend::new(),
            index.as_ref(),
            &TaskDigestRequest {
                paths: paths.unwrap_or(&[]),
                base_ref,
                target,
                max_tokens: project.config.max_response_tokens,
            },
        )?;
        let paginated =
            paginate_content(&digest, cursor, project.config.max_response_tokens, false);
        if let (true, Some(index)) = (tel.is_active(), index.as_ref()) {
            // The digest tags each affected path with its subsystem id.
            let affected: Vec<&str> = index
                .subsystems
                .iter()
                .map(|s| s.id.as_str())
                .filter(|id| digest.contains(&format!("(subsystem: `{id}`)")))
                .collect();
            let source = project_source_tokens(project, index, &affected);
            record_page(tel, "context_task", source, false, cursor, &paginated);
        }
        Ok(paginated.rendered)
    }

    /// Handler for `context_search` (D18): BM25 retrieval, optionally reranked by the `search`
    /// role; any LLM failure or unusable reply keeps the BM25 order.
    pub fn search(
        project: &ResolvedProject,
        query: &str,
        cursor: Option<&str>,
        router: &RoleRouter,
        tel: &TelemetryScope,
    ) -> Result<String> {
        Self::search_top_k(
            project,
            query,
            cursor,
            router,
            DEFAULT_SEARCH_TOP_K,
            false,
            tel,
        )
    }

    /// [`ContextHandler::search`] with an explicit result count. `compact` changes the rendering
    /// only: one `id<TAB>score<TAB>path:line,...` line per hit, `-` for a missing value.
    pub fn search_top_k(
        project: &ResolvedProject,
        query: &str,
        cursor: Option<&str>,
        router: &RoleRouter,
        top_k: usize,
        compact: bool,
        tel: &TelemetryScope,
    ) -> Result<String> {
        let index = project.load_l0_index()?;
        let retriever = Bm25Retriever::build(&index, &project.knowledge_dir)?;
        let mut hits = retriever.search_declared(&project.root, &index, query, top_k)?;
        let budget = project.config.max_response_tokens;
        // The empty answers of both forms: what was searched and what to do instead.
        const NO_MATCHES: &str = "Search covers subsystem cards, file names and declarations, \
            not the text of the code: use a text search for a word from the code.";
        const NO_MATCHES_COMPACT: &str = "no matches: cards, file names and declarations are \
            searched, not code text; use a text search for words from the code";
        let render = |hits: &[SearchHit]| -> String {
            let mut out = format!(
                "# Search Results for '{}'\n\nFound {} matching subsystems:\n\n",
                query.split_whitespace().collect::<Vec<_>>().join(" "),
                hits.len()
            );
            if hits.is_empty() {
                out.push_str(NO_MATCHES);
                out.push_str("\n\n");
            }
            for h in hits {
                let tags = index
                    .subsystems
                    .iter()
                    .find(|s| s.id == h.subsystem_id)
                    .map(|s| s.tags.join(", "))
                    .unwrap_or_default();
                // A hit known from its declarations alone has no BM25 score.
                let score = if h.score > 0.0 {
                    format!("**Score:** {:.2} | ", h.score)
                } else {
                    String::new()
                };
                out.push_str(&format!(
                    "### `{}` ({})\n{}\n> {score}**Tags:** {}",
                    h.subsystem_id, h.name, h.summary, tags
                ));
                if !h.matched_symbols.is_empty() {
                    out.push_str(&format!(" | **Symbols:** {}", h.matched_symbols.join(", ")));
                }
                if !h.declared_in.is_empty() {
                    let at: Vec<String> = h.declared_in.iter().map(|l| format!("`{l}`")).collect();
                    out.push_str(&format!(" | **Declared in:** {}", at.join(", ")));
                }
                out.push_str("\n\n");
            }
            out
        };
        let chain = &project.config.roles.search;
        let llm_enabled = !(chain.len() == 1 && chain[0].trim().eq_ignore_ascii_case(ROLE_NONE));
        let render_compact = |hits: &[SearchHit]| -> String {
            if hits.is_empty() {
                return NO_MATCHES_COMPACT.to_string();
            }
            let lines: Vec<String> = hits
                .iter()
                .map(|h| {
                    // A hit known from its declarations alone has no BM25 score.
                    let score = if h.score > 0.0 {
                        format!("{:.2}", h.score)
                    } else {
                        "-".to_string()
                    };
                    let at = if h.declared_in.is_empty() {
                        "-".to_string()
                    } else {
                        h.declared_in.join(",")
                    };
                    format!("{}\t{score}\t{at}", h.subsystem_id)
                })
                .collect();
            lines.join("\n")
        };
        // Rerank only when the whole result is a single page: a model may order differently
        // per call, which would duplicate or skip results across pages.
        if llm_enabled
            && cursor.is_none()
            && hits.len() > 1
            && !paginate_content(&render(&hits), None, budget, false).truncated
        {
            if let Some(order) = rerank_with_llm(router, query, &hits) {
                // Declaring subsystems stay in front of the model's order, and the owners of
                // a file named in the query in front of those, in their own order.
                hits.sort_by_key(|h| {
                    let position = order.iter().position(|id| *id == h.subsystem_id);
                    let position = position.filter(|_| !h.names_file);
                    let position = position.unwrap_or(usize::MAX);
                    (!h.names_file, h.declared_in.is_empty(), position)
                });
            }
        }
        // The rerank above is decided on the Markdown in both forms, so their order agrees.
        let paginated = if compact {
            paginate_lines(&render_compact(&hits), cursor, budget)
        } else {
            paginate_content(&render(&hits), cursor, budget, false)
        };
        if tel.is_active() {
            let ids: Vec<&str> = hits.iter().map(|h| h.subsystem_id.as_str()).collect();
            let source = project_source_tokens(project, &index, &ids);
            record_page(
                tel,
                "context_search",
                source,
                hits.is_empty(),
                cursor,
                &paginated,
            );
        }
        Ok(paginated.rendered)
    }
}
