//! Shared init/update orchestration for the CLI and MCP: detect → optional LLM
//! enrichment (`ci-llm`) → generate/update the knowledge base (`ci-core`).

use anyhow::{bail, Result};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use ci_core::analysis::generator::{self, GenerateOptions, PlanOptions, UpdatePlan};
use ci_core::analysis::recover::{conflicted_cards, ConflictedBase};
use ci_core::analysis::subsystems::build_deterministic;
use ci_core::analysis::{detector, ProjectAnalysis};
use ci_core::config::{Config, RtkMode, StorageMode, ROLE_NONE};
use ci_core::openviking::OkfCard;
use ci_core::storage::{L0Index, SubsystemInfo};
use ci_core::SummarySource;
use ci_llm::enrich::{enrich_subsystems, EnrichOutcome, FailureReason};
use ci_llm::{PromptTemplateRegistry, RoleName, RoleRouter};

use crate::handlers::ResolvedProject;

/// An `AGENTS.md` that `update` leaves to a person, as `check` and `update` name it.
const AGENTS_MD_CONFLICT: &str = "AGENTS.md: unresolved merge conflict; resolve it by hand, then run `context-init update --prune`";

/// Options shared by [`run_init`] and [`run_update`].
#[derive(Debug, Clone, Copy, Default)]
pub struct PipelineOptions<'a> {
    /// Deep AST scan (symbols).
    pub deep: bool,
    /// Overwrite an existing knowledge base (`init` only).
    pub force: bool,
    /// Analyze and validate only; write nothing (`init` only).
    pub dry_run: bool,
    /// Refresh the navigation section of the repo's `AGENTS.md`.
    pub with_agents_md: bool,
    /// Prune deleted root and split subsystems from the knowledge base (`update` only).
    pub prune: bool,
    /// `--model` / MCP `model` override for the role chain (D16).
    pub model_override: Option<&'a str>,
}

/// Result of a pipeline run.
#[derive(Debug, Clone)]
pub struct PipelineOutcome {
    pub analysis: ProjectAnalysis,
    pub subsystems: Vec<SubsystemInfo>,
    /// Knowledge dir that was written (or would be, for dry runs).
    pub knowledge_dir: PathBuf,
    pub enrich: EnrichOutcome,
    /// What `update` did about merge conflicts and what it left to a person, one line each.
    pub recovery: Vec<String>,
    /// Subsystems added (`update`) or created (`init`).
    pub added: usize,
    /// Existing subsystems refreshed (`update` only).
    pub updated: usize,
    /// Subsystems pruned from knowledge base (`update` only).
    pub pruned: usize,
    /// IDs of subsystems removed by prune, for actionable reporting.
    pub pruned_ids: Vec<String>,
    /// `update` found no subsystem that needs LLM enrichment (no model was consulted).
    pub nothing_to_enrich: bool,
    /// Files in scope that Git does not track and the run therefore left out.
    pub skipped_untracked: Vec<String>,
}

/// Builds a fresh knowledge base in the configured storage (`config.storage`).
pub fn run_init(
    project: &ResolvedProject,
    router: &RoleRouter,
    opts: &PipelineOptions,
) -> Result<PipelineOutcome> {
    let (analysis, mut subsystems, enrich, _) =
        analyze(project, router, RoleName::Init, opts, None)?;
    let knowledge_dir = project.knowledge_dir.clone();
    let agents_md = opts.with_agents_md.then_some(project.storage);
    let gen_opts = GenerateOptions {
        force: opts.force,
        dry_run: opts.dry_run,
        agents_md,
    };
    generator::generate(&analysis, &subsystems, &knowledge_dir, &gen_opts)?;
    let enrich = if opts.dry_run {
        enrich
    } else {
        apply_enrichment(&analysis, &knowledge_dir, enrich, agents_md)
    };
    if matches!(enrich, EnrichOutcome::Enriched { .. }) {
        // Report what the knowledge base now holds, LLM summaries included.
        if let Ok(index) = L0Index::load_from_file(&knowledge_dir.join("L0_index.json")) {
            subsystems = index.subsystems;
        }
    }
    Ok(PipelineOutcome {
        added: subsystems.len(),
        updated: 0,
        pruned: 0,
        pruned_ids: Vec::new(),
        nothing_to_enrich: false,
        recovery: Vec::new(),
        skipped_untracked: analysis.skipped_untracked.clone(),
        analysis,
        subsystems,
        knowledge_dir,
        enrich,
    })
}

/// Re-detects the project and merges the result into the active knowledge base.
pub fn run_update(
    project: &ResolvedProject,
    router: &RoleRouter,
    opts: &PipelineOptions,
) -> Result<PipelineOutcome> {
    validate_model_override(&project.config, opts.model_override)?;
    let mut recovery = recover_from_conflict(project, opts.deep)?;
    match update_base(project, router, opts) {
        Ok(mut out) => {
            recovery.append(&mut out.recovery);
            out.recovery = recovery;
            Ok(out)
        }
        // The next run finds a healthy base and cannot tell what was dropped: say it now.
        Err(err) if !recovery.is_empty() => Err(err.context(recovery.join("\n"))),
        Err(err) => Err(err),
    }
}

/// The update proper, of a base without conflict markers in its index.
fn update_base(
    project: &ResolvedProject,
    router: &RoleRouter,
    opts: &PipelineOptions,
) -> Result<PipelineOutcome> {
    let existing = project.load_l0_index().unwrap_or_default();
    let agents_md = opts.with_agents_md.then_some(project.storage);
    let ProjectPlan {
        analysis,
        subsystems,
        plan,
    } = plan_project(project, &existing, opts.deep, opts.prune, agents_md)?;
    let (enrich, nothing_to_enrich) = enrich_targets(
        project,
        router,
        RoleName::Update,
        opts,
        &analysis,
        &subsystems,
        Some(&existing),
    );
    let knowledge_dir = project.knowledge_dir.clone();
    let recovery = plan
        .agents_md_conflict
        .then(|| AGENTS_MD_CONFLICT.to_string())
        .into_iter()
        .collect();
    let report = if knowledge_dir.join("L0_index.json").is_file() {
        generator::apply_plan(&plan)?;
        plan.report
    } else {
        generator::update_with_report(
            &analysis,
            &subsystems,
            &knowledge_dir,
            agents_md,
            opts.prune,
        )?
    };
    let enrich = apply_enrichment(&analysis, &knowledge_dir, enrich, agents_md);
    Ok(PipelineOutcome {
        skipped_untracked: analysis.skipped_untracked.clone(),
        analysis,
        subsystems,
        knowledge_dir,
        enrich,
        added: report.stats.added,
        updated: report.stats.updated,
        pruned: report.stats.pruned,
        pruned_ids: report.pruned_ids,
        nothing_to_enrich,
        recovery,
    })
}

/// Turns a base with conflict markers into a readable one that the regular update can start
/// from (see [`recover`]). Returns the lines to show; empty when there was no conflict.
fn recover_from_conflict(project: &ResolvedProject, deep: bool) -> Result<Vec<String>> {
    let Some(base) = ConflictedBase::read(&project.root, &project.knowledge_dir)? else {
        return Ok(Vec::new());
    };
    if let Some(msg) = generator::newer_generator_message(&base.index) {
        anyhow::bail!(msg);
    }
    let deep = deep || generator::recorded_deep(&base.index);
    let analysis = detect_for(project, deep, &base.index)?;
    let mut lines = vec![
        "recovered the knowledge base from a merge conflict; `git add` it with the resolved sources"
            .to_string(),
    ];
    lines.extend(base.resolve(&analysis)?);
    Ok(lines)
}

/// A detection together with the update it implies.
pub struct ProjectPlan {
    pub analysis: ProjectAnalysis,
    pub subsystems: Vec<SubsystemInfo>,
    pub plan: UpdatePlan,
}

/// Detects the project the way the knowledge base sees it and plans the update. The one
/// place that decides what `update` writes and what `check` calls drift.
///
/// Depth: `--deep` when asked or when the index looks deep-built; otherwise plain, unless a
/// deep detection explains the index with fewer changes (a small base built with `--deep`
/// must not be rewritten into a plain one by a routine `update`).
///
/// Without an index the plan is an empty one: `update` then generates from scratch.
pub fn plan_project(
    project: &ResolvedProject,
    existing: &L0Index,
    deep: bool,
    prune: bool,
    agents_md: Option<StorageMode>,
) -> Result<ProjectPlan> {
    let opts = PlanOptions { prune, agents_md };
    let has_index = project.knowledge_dir.join("L0_index.json").is_file();
    let build = |deep: bool| -> Result<ProjectPlan> {
        let analysis = detect_for(project, deep, existing)?;
        let subsystems = build_deterministic(&analysis);
        let plan = if has_index {
            generator::plan_update(&analysis, &subsystems, &project.knowledge_dir, &opts)?
        } else {
            empty_plan(existing)
        };
        Ok(ProjectPlan {
            analysis,
            subsystems,
            plan,
        })
    };
    let deep_base = deep || generator::recorded_deep(existing);
    let first = build(deep_base)?;
    let has_symbols = existing
        .subsystems
        .iter()
        .any(|s| !s.key_symbols.is_empty());
    if deep_base || first.plan.is_empty() || !has_symbols {
        return Ok(first);
    }
    let second = build(true)?;
    let changes = |p: &ProjectPlan| p.plan.changed_ids.len() + p.plan.new_ids.len();
    Ok(if changes(&second) < changes(&first) {
        second
    } else {
        first
    })
}

fn empty_plan(index: &L0Index) -> UpdatePlan {
    UpdatePlan {
        index: index.clone(),
        files: Vec::new(),
        removals: Vec::new(),
        report: generator::UpdateReport::default(),
        changed_ids: Vec::new(),
        new_ids: Vec::new(),
        project_files: Vec::new(),
        agents_md_conflict: false,
    }
}

/// Full drift report shared by the CLI `check` and the MCP `context_check`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FullDriftReport {
    pub has_drift: bool,
    pub missing_in_fs: Vec<String>,
    pub untracked_in_knowledge: Vec<String>,
    pub up_to_date_count: usize,
    pub git_stale: bool,
    pub stale_subsystems: Vec<String>,
    /// Cards without OKF frontmatter, an index from a newer generator, project files
    /// (`cli/commands.md`, `AGENTS.md`, ...) that `update` would rewrite.
    pub format_issues: Vec<String>,
    /// Files in scope that Git does not track and the check therefore left out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped_untracked: Vec<String>,
}

impl FullDriftReport {
    /// One-line summary shared by `check --compact` and the MCP `context_check` message.
    /// `git_stale` lists the ids of cards older than their sources.
    pub fn compact_line(&self) -> String {
        if !self.has_drift {
            return format!("OK: {} subsystems up-to-date", self.up_to_date_count);
        }
        let prune_hint = if self.missing_in_fs.is_empty() {
            ""
        } else {
            " (use update --prune / prune=true to clean removed subsystems)"
        };
        format!(
            "DRIFT: up_to_date={}, missing=[{}], untracked=[{}], git_stale=[{}], format=[{}]{}",
            self.up_to_date_count,
            self.missing_in_fs.join(", "),
            self.untracked_in_knowledge.join(", "),
            self.stale_subsystems.join(", "),
            self.format_issues.join("; "),
            prune_hint
        )
    }
}

/// Compares the knowledge base with the source tree: the drift is exactly what
/// `update --prune` would write (see [`plan_project`]), sorted into the report's lists. A
/// missing index is an error (with a storage-mismatch hint), never reported as drift.
pub fn run_check(project: &ResolvedProject) -> Result<FullDriftReport> {
    let index = project.load_l0_index()?;
    if let Some(msg) = generator::newer_generator_message(&index) {
        anyhow::bail!(msg);
    }
    let agents_md = project.config.touch_agents_md.then_some(project.storage);
    let ProjectPlan { analysis, plan, .. } = plan_project(project, &index, false, true, agents_md)?;
    let missing_in_fs = plan.report.pruned_ids.clone();
    let untracked_in_knowledge = plan.new_ids.clone();
    // A card without frontmatter that `update` would rewrite is a format problem, not a stale
    // card; a hand-edited one is never in the plan.
    let mut frontmatter_issues: Vec<String> = Vec::new();
    let mut stale_subsystems: Vec<String> = Vec::new();
    for id in plan
        .changed_ids
        .iter()
        .filter(|id| !missing_in_fs.contains(id))
    {
        let headless = index
            .subsystems
            .iter()
            .find(|s| &s.id == id)
            .and_then(|s| project.card_file(s))
            .and_then(|card| fs::read_to_string(card).ok())
            .is_some_and(|text| OkfCard::parse(&text).is_err());
        if headless {
            frontmatter_issues.push(format!("{id}: missing OKF frontmatter"));
        } else {
            stale_subsystems.push(id.clone());
        }
    }
    let up_to_date_count = index
        .subsystems
        .len()
        .saturating_sub(missing_in_fs.len() + stale_subsystems.len() + frontmatter_issues.len());
    // The index files are listed only when nothing else explains them.
    let explained = !missing_in_fs.is_empty()
        || !untracked_in_knowledge.is_empty()
        || !stale_subsystems.is_empty();
    let explained = explained || !frontmatter_issues.is_empty();
    let format_issues: Vec<String> = frontmatter_issues
        .into_iter()
        .chain(
            plan.project_files
                .iter()
                .filter(|f| !(explained && f.starts_with("L0_index")))
                .map(|f| format!("{f}: out of date; run `context-init update` and commit it")),
        )
        .collect();
    // Edited by hand in both merged branches: `update` leaves such a card to a person.
    let mut conflicts: Vec<String> = conflicted_cards(&project.root, &project.knowledge_dir)
        .iter()
        .map(|id| {
            format!("{id}: unresolved merge conflict in subsystems/{id}.md; run `context-init update --prune`, and resolve by hand the cards it names")
        })
        .collect();
    if plan.agents_md_conflict {
        conflicts.push(AGENTS_MD_CONFLICT.to_string());
    }
    let has_drift = !plan.is_empty() || !conflicts.is_empty();
    let format_issues = [conflicts, format_issues].concat();
    Ok(FullDriftReport {
        has_drift,
        missing_in_fs,
        untracked_in_knowledge,
        up_to_date_count,
        git_stale: !stale_subsystems.is_empty(),
        stale_subsystems,
        format_issues,
        skipped_untracked: analysis.skipped_untracked,
    })
}

/// Ids of the subsystems whose entry or generator-owned card `update` would change: what
/// `stale` means in `check` and in the MCP replies. Computed from a full detection.
pub fn stale_subsystem_ids(project: &ResolvedProject) -> Result<BTreeSet<String>> {
    let index = project.load_l0_index()?;
    let ProjectPlan { plan, .. } = plan_project(project, &index, false, false, None)?;
    Ok(plan.changed_ids.into_iter().collect())
}

/// Rejects a `--model` / MCP `model` override naming an alias that is neither `none` nor in
/// `[models]` (M7).
pub fn validate_model_override(config: &Config, model_override: Option<&str>) -> Result<()> {
    let Some(ovr) = model_override else {
        return Ok(());
    };
    // Empty elements are skipped, exactly like `RoleRouter::resolve_chain`.
    for alias in ovr.split(',').map(str::trim).filter(|a| !a.is_empty()) {
        if !(alias.eq_ignore_ascii_case(ROLE_NONE) || config.models.contains_key(alias)) {
            bail!("Unknown model alias '{}' in --model override", alias);
        }
    }
    Ok(())
}

/// Refreshes the stale cards without LLM enrichment: the deterministic update, applied. It
/// writes only what differs, so a card whose content is current is never touched, and a
/// second call writes nothing.
pub fn refresh_stale_card(project: &ResolvedProject) -> Result<()> {
    let index = project.load_l0_index()?;
    let ProjectPlan { plan, .. } = plan_project(project, &index, false, false, None)?;
    generator::apply_plan(&plan)
}

/// Hint for a project whose active knowledge dir has no index while the other storage mode
/// holds one (the mode was switched or the base was created under a different setting).
pub fn storage_mismatch_hint(project: &ResolvedProject) -> Option<String> {
    if project.knowledge_dir.join("L0_index.json").is_file() {
        return None;
    }
    let other = match project.storage {
        StorageMode::Repo => StorageMode::Central,
        StorageMode::Central => StorageMode::Repo,
    };
    let other_dir = project.knowledge_dir_for(other);
    if other_dir.join("L0_index.json").is_file() {
        return Some(format!(
            "Knowledge base found at {}, but storage = \"{}\". Run `context-init migrate --to {}` or set storage = \"{}\" in .context-init.toml.",
            other_dir.display(),
            project.storage.as_str(),
            other.as_str(),
            other.as_str()
        ));
    }
    let legacy_dir = project.root.join(".agents/knowledge");
    if legacy_dir.join("L0_index.json").is_file() {
        return Some(format!(
            "Legacy knowledge base found at {}, but context-init now uses .context-init/knowledge. Run `context-init update` to refresh to the modern location.",
            legacy_dir.display()
        ));
    }
    None
}

/// Ids of the fresh subsystems whose summary an LLM should (re)write on `update`: new ones,
/// ones whose set of file paths changed and ones already flagged `needs_review`. Summaries of
/// unchanged subsystems, heuristic ones included, are left alone: otherwise `update` would
/// rewrite the knowledge base and AGENTS.md whenever a model happens to be reachable (B4).
pub fn subsystems_needing_enrichment(existing: &L0Index, fresh: &[SubsystemInfo]) -> Vec<String> {
    let paths = |s: &SubsystemInfo| -> BTreeSet<String> {
        s.files.iter().map(|f| f.path.clone()).collect()
    };
    fresh
        .iter()
        .filter(
            |f| match existing.subsystems.iter().find(|e| e.id == f.id) {
                None => true,
                Some(e) => e.needs_review || paths(e) != paths(f),
            },
        )
        .map(|f| f.id.clone())
        .collect()
}

/// Detects the project and asks the role's model about its subsystems (`init`).
fn analyze(
    project: &ResolvedProject,
    router: &RoleRouter,
    role: RoleName,
    opts: &PipelineOptions,
    existing: Option<&L0Index>,
) -> Result<(ProjectAnalysis, Vec<SubsystemInfo>, EnrichOutcome, bool)> {
    validate_model_override(&project.config, opts.model_override)?;
    let recorded = existing.cloned().unwrap_or_default();
    let analysis = detect_for(project, opts.deep, &recorded)?;
    let subsystems = build_deterministic(&analysis);
    let (enrich, nothing_to_enrich) = enrich_targets(
        project,
        router,
        role,
        opts,
        &analysis,
        &subsystems,
        existing,
    );
    Ok((analysis, subsystems, enrich, nothing_to_enrich))
}

/// Asks the role's model about the subsystems; with `existing` (the `update` case) only
/// about [`subsystems_needing_enrichment`]. The flag is true when `update` had nothing to
/// enrich, so no model was consulted and no package was created.
fn enrich_targets(
    project: &ResolvedProject,
    router: &RoleRouter,
    role: RoleName,
    opts: &PipelineOptions,
    analysis: &ProjectAnalysis,
    subsystems: &[SubsystemInfo],
    existing: Option<&L0Index>,
) -> (EnrichOutcome, bool) {
    let prompts = PromptTemplateRegistry::new(project.config.language.clone());
    let targets: Vec<SubsystemInfo> = match existing {
        Some(existing) => {
            let ids = subsystems_needing_enrichment(existing, subsystems);
            subsystems
                .iter()
                .filter(|s| ids.contains(&s.id))
                .cloned()
                .collect()
        }
        None => subsystems.to_vec(),
    };
    let nothing_to_enrich = existing.is_some() && targets.is_empty();
    let mut enrich = if opts.dry_run || nothing_to_enrich {
        EnrichOutcome::Skipped
    } else {
        enrich_subsystems(
            router,
            &prompts,
            role,
            analysis,
            &targets,
            opts.model_override,
        )
    };
    if let EnrichOutcome::PendingAgent(pkg) = &mut enrich {
        // `context_submit` applies the answer to this project only, re-analyzed at the same
        // depth, and refreshes AGENTS.md when this run wrote it.
        pkg.deep = opts.deep;
        pkg.agents_md = opts.with_agents_md;
        pkg.project_root = Some(project.root.clone());
    }
    (enrich, nothing_to_enrich)
}

/// Deterministic project analysis as the knowledge base sees it: Git-scoped (files Git does
/// not track do not exist), with the project name and the `rtk` form of the commands settled
/// against what the index already records, so that every checkout of the same commit renders
/// the same files. The index is the project's own record (`L0Index::default()` before the first
/// `init`).
pub fn detect_for(
    project: &ResolvedProject,
    deep: bool,
    recorded: &L0Index,
) -> Result<ProjectAnalysis> {
    let rtk = &project.config.integrations;
    let with_rtk = match rtk.rtk {
        // Automatic: the index decides, the machine only for the very first run.
        RtkMode::Auto => {
            generator::recorded_rtk(recorded).unwrap_or_else(|| rtk.resolve_rtk_active())
        }
        _ => rtk.resolve_rtk_active(),
    };
    let mut analysis = detector::analyze_project_with_cache(
        &project.root,
        &detector::AnalyzeOptions {
            deep,
            with_rtk,
            split_threshold_tokens: project.config.split_threshold_tokens,
            scope: project.config.scope.clone(),
            tracked_only: true,
        },
        Some(&project.storage_paths.cache_dir),
    )?;
    generator::settle_name(&mut analysis, &recorded.project);
    Ok(analysis)
}

/// [`detect_for`] against the project's own index (empty when there is none).
pub fn detect(project: &ResolvedProject, deep: bool) -> Result<ProjectAnalysis> {
    let recorded = project.load_l0_index().unwrap_or_default();
    detect_for(project, deep, &recorded)
}

/// Applies LLM summaries to the freshly written knowledge base with `llm` provenance. Only
/// subsystems whose summary is still heuristic, or flagged `needs_review` (a non-heuristic
/// summary whose file set changed), are overwritten: manual, agent and earlier LLM summaries
/// stay (B1). Like enrichment itself, a failure here never fails the pipeline: the
/// deterministic base stays and the outcome turns into a warning.
fn apply_enrichment(
    analysis: &ProjectAnalysis,
    knowledge_dir: &Path,
    enrich: EnrichOutcome,
    agents_md: Option<StorageMode>,
) -> EnrichOutcome {
    let EnrichOutcome::Enriched {
        updates,
        model,
        missing,
    } = enrich
    else {
        return enrich;
    };
    let asked: Vec<String> = updates
        .iter()
        .map(|u| u.id.clone())
        .chain(missing.iter().cloned())
        .collect();
    let failed = |e: anyhow::Error| EnrichOutcome::Failed {
        warning: format!("{e:#}"),
        missing: asked.clone(),
        reason: FailureReason::Error,
    };
    let index = match L0Index::load_from_file(&knowledge_dir.join("L0_index.json")) {
        Ok(index) => index,
        Err(e) => return failed(e),
    };
    let updates: Vec<_> = updates
        .into_iter()
        .filter(|u| {
            index.subsystems.iter().any(|s| {
                s.id == u.id && (s.summary_source == SummarySource::Heuristic || s.needs_review)
            })
        })
        .collect();
    if !updates.is_empty() {
        if let Err(e) = generator::apply_summaries(
            analysis,
            knowledge_dir,
            &updates,
            SummarySource::Llm,
            Some(&model),
            agents_md,
        ) {
            return failed(e);
        }
    }
    EnrichOutcome::Enriched {
        updates,
        model,
        missing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ci_core::config::{ModelConfig, ModelKind};

    fn cfg_with(alias: &str) -> Config {
        let mut c = Config::default();
        c.models.insert(
            alias.to_string(),
            ModelConfig {
                kind: ModelKind::Agent,
                model: None,
                endpoint: None,
                command: None,
                timeout_ms: None,
                max_input_tokens: None,
            },
        );
        c
    }

    fn report() -> FullDriftReport {
        FullDriftReport {
            has_drift: true,
            missing_in_fs: vec!["m".into()],
            untracked_in_knowledge: vec![],
            up_to_date_count: 3,
            git_stale: true,
            stale_subsystems: vec!["a".into(), "b".into()],
            format_issues: vec![],
            skipped_untracked: vec![],
        }
    }

    #[test]
    fn compact_line_lists_stale_ids() {
        let line = report().compact_line();
        assert!(line.contains("git_stale=[a, b]"), "{line}");
        assert!(line.contains("missing=[m]"), "{line}");
        let mut ok = report();
        ok.has_drift = false;
        assert!(ok.compact_line().starts_with("OK: 3"));
    }

    #[test]
    fn model_override_ignores_empty_elements_like_the_router() {
        let c = cfg_with("a");
        assert!(validate_model_override(&c, Some("a,")).is_ok());
        assert!(validate_model_override(&c, Some("a, none")).is_ok());
        assert!(validate_model_override(&c, Some("a,typo")).is_err());
    }

    use crate::handlers::ResolvedProject;
    use ci_llm::provider::{LlmProvider, LlmRequest, LlmResponse, ProviderCapabilities};
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    /// Counts calls and describes every subsystem listed in the prompt, so each call has
    /// summaries it could write.
    struct CountingProvider {
        calls: Arc<AtomicUsize>,
    }

    impl LlmProvider for CountingProvider {
        fn complete(&self, req: &LlmRequest) -> anyhow::Result<LlmResponse> {
            let call = self.calls.fetch_add(1, Ordering::SeqCst);
            let subsystems: Vec<_> = format!("{req:?}")
                .split("- id `")
                .skip(1)
                .filter_map(|rest| rest.split('`').next())
                .map(|id| {
                    serde_json::json!({"id": id, "name": id, "summary": format!("LLM {call}")})
                })
                .collect();
            Ok(LlmResponse {
                content: serde_json::json!({ "subsystems": subsystems }).to_string(),
                model: "mock-model".to_string(),
                provider_kind: ModelKind::Command,
                alias: "mock".to_string(),
                tokens_in: 0,
                tokens_out: 0,
                latency_ms: 0,
                retries: 0,
                fallback_used: false,
                work_package: None,
            })
        }

        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities::default()
        }

        fn kind(&self) -> ModelKind {
            ModelKind::Command
        }

        fn alias(&self) -> &str {
            "mock"
        }
    }

    /// A one-file project in a fresh temp dir and a router whose `init` and `update` roles
    /// resolve to a [`CountingProvider`].
    fn mock_project(tag: &str) -> (ResolvedProject, RoleRouter, Arc<AtomicUsize>) {
        let root = std::env::temp_dir().join(format!(
            "context-init-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system clock")
                .as_nanos()
        ));
        fs::create_dir_all(root.join("src")).expect("create fixture");
        fs::write(root.join("src/lib.rs"), "pub fn example() {}\n").expect("write fixture");

        let project = ResolvedProject::load(root.clone()).expect("load project");
        let mut config = project.config.clone();
        config.models.insert(
            "mock".to_string(),
            ModelConfig {
                kind: ModelKind::Command,
                model: None,
                endpoint: None,
                command: Some(vec!["mock".to_string()]),
                timeout_ms: None,
                max_input_tokens: None,
            },
        );
        config.roles.set(RoleName::Init, vec!["mock".to_string()]);
        config.roles.set(RoleName::Update, vec!["mock".to_string()]);
        let mut router = RoleRouter::new(config, None).expect("create router");
        let calls = Arc::new(AtomicUsize::new(0));
        router.register_provider(
            "mock",
            CountingProvider {
                calls: Arc::clone(&calls),
            },
        );

        (project, router, calls)
    }

    #[test]
    fn init_dry_run_does_not_call_llm_provider() {
        let (project, router, calls) = mock_project("dry-run");
        let opts = PipelineOptions {
            dry_run: true,
            with_agents_md: false,
            ..PipelineOptions::default()
        };
        run_init(&project, &router, &opts).expect("dry-run init");

        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(!project.knowledge_dir.exists());
        fs::remove_dir_all(&project.root).expect("remove fixture");
    }

    #[test]
    fn repeated_update_neither_calls_llm_nor_rewrites_agents_md() {
        let (project, router, calls) = mock_project("repeated-update");
        let opts = PipelineOptions {
            with_agents_md: true,
            ..PipelineOptions::default()
        };
        let snapshot = || {
            [
                project.root.join("AGENTS.md"),
                project.knowledge_dir.join("L0_index.json"),
                project.knowledge_dir.join("L0_index.md"),
            ]
            .map(|path| fs::read_to_string(path).expect("generated file"))
        };
        // How many model calls one more `update` makes.
        let update = || {
            let before = calls.load(Ordering::SeqCst);
            run_update(&project, &router, &opts).expect("update");
            calls.load(Ordering::SeqCst) - before
        };

        run_init(&project, &router, &opts).expect("init");
        assert_eq!(calls.load(Ordering::SeqCst), 1, "init consults the model");
        let initial = snapshot();
        assert_eq!(update(), 0);
        assert_eq!(update(), 0);
        assert_eq!(snapshot(), initial);

        fs::write(project.root.join("src/extra.rs"), "pub fn extra() {}\n").expect("add file");
        assert_eq!(update(), 1, "a changed file set is described again");
        let described = snapshot();
        assert_eq!(update(), 0);
        assert_eq!(snapshot(), described);
        fs::remove_dir_all(&project.root).expect("remove fixture");
    }
}
