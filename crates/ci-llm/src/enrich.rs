//! Optional LLM enrichment of deterministic subsystems via `RoleRouter` (D16).
//! Replaces the legacy ad-hoc Ollama path: Ollama is just a `[models.*]` provider.

use ci_core::analysis::generator::SummaryUpdate;
use ci_core::analysis::ProjectAnalysis;
use ci_core::storage::SubsystemInfo;

use crate::provider::inspect_execution_error;
use crate::providers::parse_subsystem_summaries;
use crate::{
    AgentWorkPackage, PromptTemplateRegistry, PromptVars, RoleExecutionOutcome, RoleName,
    RoleRouter,
};

/// Result of [`enrich_subsystems`]. Enrichment never fails the pipeline.
#[derive(Debug, Clone, PartialEq)]
pub enum EnrichOutcome {
    /// The role resolved to deterministic `none`; nothing changed.
    Skipped,
    /// The model answered with these summaries for known subsystems; the caller applies them
    /// (`generator::apply_summaries`) with `model` as the recorded alias.
    Enriched {
        updates: Vec<SummaryUpdate>,
        model: String,
        /// Subsystems the model was asked about and left without a summary.
        missing: Vec<String>,
    },
    /// The role resolved to an `agent` model: the harness must answer this package via
    /// `context_submit`.
    PendingAgent(Box<AgentWorkPackage>),
    /// The provider chain failed; nothing is to be applied. `missing` are the subsystems the
    /// model was asked about.
    Failed {
        warning: String,
        missing: Vec<String>,
        reason: FailureReason,
    },
}

/// Why subsystems were left without a new description.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureReason {
    /// The model answered, but with nothing for them.
    Empty,
    /// The provider ran out of its time budget.
    Timeout,
    Error,
}

impl std::fmt::Display for FailureReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Empty => "empty",
            Self::Timeout => "timeout",
            Self::Error => "error",
        })
    }
}

/// Asks the model chain for `role` to improve subsystem summaries and tags. Returns the
/// answer as updates keyed by subsystem id without changing `subsystems`: unknown ids and
/// items without a summary are dropped, so the set of subsystems always stays the
/// detector's.
pub fn enrich_subsystems(
    router: &RoleRouter,
    prompts: &PromptTemplateRegistry,
    role: RoleName,
    analysis: &ProjectAnalysis,
    subsystems: &[SubsystemInfo],
    model_override: Option<&str>,
) -> EnrichOutcome {
    let schema = crate::default_role_json_schema(role);
    let vars = PromptVars::with_facts(subsystem_facts(analysis, subsystems))
        .project(analysis.name.clone())
        .json_schema(schema.to_string());
    let req = prompts.to_llm_request(role, &vars);

    let failed = |e: anyhow::Error, reason| EnrichOutcome::Failed {
        warning: format!("{e:#}"),
        missing: subsystems.iter().map(|s| s.id.clone()).collect(),
        reason,
    };
    let resp = match router.execute(&req, model_override) {
        Ok(RoleExecutionOutcome::Deterministic { .. }) => return EnrichOutcome::Skipped,
        Ok(RoleExecutionOutcome::Completed(resp)) => resp,
        Err(e) => {
            let reason = match inspect_execution_error(&e) {
                Some(m) if m.timed_out => FailureReason::Timeout,
                Some(m) if m.empty_reply => FailureReason::Empty,
                _ => FailureReason::Error,
            };
            return failed(e, reason);
        }
    };
    if let Some(pkg) = resp.work_package {
        return EnrichOutcome::PendingAgent(Box::new(pkg));
    }
    match parse_subsystem_summaries(&resp.content) {
        Ok(items) => {
            let mut updates: Vec<SummaryUpdate> = Vec::new();
            for item in items {
                let known = subsystems.iter().any(|s| s.id == item.id);
                // A blank summary carries nothing to attribute to the model.
                if !known || item.summary.trim().is_empty() {
                    continue;
                }
                updates.push(SummaryUpdate {
                    id: item.id,
                    name: (!item.name.trim().is_empty()).then_some(item.name),
                    summary: item.summary,
                    // An empty list keeps the existing tags, as in `context_submit`.
                    tags: (!item.tags.is_empty()).then_some(item.tags),
                });
            }
            let missing = subsystems
                .iter()
                .filter(|s| !updates.iter().any(|u| u.id == s.id))
                .map(|s| s.id.clone())
                .collect();
            EnrichOutcome::Enriched {
                updates,
                model: resp.alias,
                missing,
            }
        }
        Err(e) if resp.content.trim().is_empty() => failed(e, FailureReason::Empty),
        Err(e) => failed(e, FailureReason::Error),
    }
}

/// Ids named in a notice; the rest are only counted so the line stays readable.
const MAX_LISTED_IDS: usize = 20;

/// The "Left without a new description" sentence, `None` when nothing was left out.
fn left_without(reason: FailureReason, ids: &[String]) -> Option<String> {
    if ids.is_empty() {
        return None;
    }
    let mut list = ids[..ids.len().min(MAX_LISTED_IDS)].join(", ");
    if ids.len() > MAX_LISTED_IDS {
        list.push_str(&format!(" and {} more", ids.len() - MAX_LISTED_IDS));
    }
    Some(format!(
        "Left without a new description ({reason}): {list}."
    ))
}

/// One-line CLI notice for an enrichment outcome (`None` when there is nothing to say).
/// The CLI has no harness to answer an agent package, so it keeps deterministic results.
pub fn cli_outcome_message(outcome: &EnrichOutcome) -> Option<String> {
    match outcome {
        EnrichOutcome::Skipped => None,
        EnrichOutcome::Enriched {
            updates,
            model,
            missing,
        } => {
            let mut msg = format!(
                "LLM enrichment ({model}) updated {} subsystem(s).",
                updates.len()
            );
            if let Some(left) = left_without(FailureReason::Empty, missing) {
                msg.push_str(&format!(" {left}"));
            }
            Some(msg)
        }
        EnrichOutcome::PendingAgent(_) => Some(
            "Model kind \"agent\" is answered by an AI harness over MCP (context_init); \
             the CLI keeps deterministic summaries."
                .to_string(),
        ),
        // The list goes before the cause: a cause can carry a whole raw reply, and a long MCP
        // reply is cut at its end.
        EnrichOutcome::Failed {
            warning,
            missing,
            reason,
        } => {
            let mut msg = "LLM enrichment failed, keeping deterministic summaries.".to_string();
            if let Some(left) = left_without(*reason, missing) {
                msg.push_str(&format!(" {left}"));
            }
            let cause = warning.lines().collect::<Vec<_>>().join(" ");
            msg.push_str(&format!(" Cause: {cause}"));
            Some(msg)
        }
    }
}

/// Grounded facts for the prompt: the existing subsystem ids (which the answer must
/// reuse) with their key files, entrypoints and symbols.
fn subsystem_facts(analysis: &ProjectAnalysis, subsystems: &[SubsystemInfo]) -> String {
    let mut facts = format!(
        "Project: {}\nType: {}\nDescription: {}\nUse exactly these subsystem ids:\n",
        analysis.name,
        analysis.project_type.display_name(),
        analysis.description
    );
    for s in subsystems {
        let files: Vec<&str> = if s.key_files.is_empty() {
            s.files.iter().take(5).map(|f| f.path.as_str()).collect()
        } else {
            s.key_files.iter().take(5).map(String::as_str).collect()
        };
        let symbols: Vec<&str> = s.key_symbols.iter().take(5).map(String::as_str).collect();
        facts.push_str(&format!(
            "- id `{}` ({}): files [{}]; entrypoints [{}]; symbols [{}]\n",
            s.id,
            s.name,
            files.join(", "),
            s.entrypoints.join(", "),
            symbols.join(", ")
        ));
    }
    facts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{LlmProvider, LlmRequest, LlmResponse, ProviderCapabilities};
    use crate::providers::ProviderRegistry;
    use crate::{PromptTemplateRegistry, RoleName, RoleRouter};
    use ci_core::analysis::ProjectAnalysis;
    use ci_core::config::{Config, ModelConfig, ModelKind};
    use ci_core::storage::{ProjectCommands, ProjectType, SubsystemInfo};
    use std::path::PathBuf;

    struct Scripted {
        reply: Result<String, String>,
    }

    impl LlmProvider for Scripted {
        fn complete(&self, _req: &LlmRequest) -> anyhow::Result<LlmResponse> {
            let content = self.reply.clone().map_err(anyhow::Error::msg)?;
            Ok(LlmResponse {
                content,
                model: "scripted".to_string(),
                provider_kind: ModelKind::Command,
                alias: "scripted".to_string(),
                tokens_in: 1,
                tokens_out: 1,
                latency_ms: 0,
                retries: 0,
                fallback_used: false,
                work_package: None,
            })
        }
        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities {
                supports_json_schema: true,
                supports_streaming: false,
                is_agent_handoff: false,
                max_context_tokens: None,
            }
        }
        fn kind(&self) -> ModelKind {
            ModelKind::Command
        }
        fn alias(&self) -> &str {
            "scripted"
        }
    }

    fn router_with(reply: Result<&str, &str>) -> RoleRouter {
        let mut cfg = Config::default();
        cfg.roles.init = vec!["scripted".to_string()];
        let mut registry = ProviderRegistry::new();
        registry.register(
            "scripted",
            Scripted {
                reply: reply.map(str::to_string).map_err(str::to_string),
            },
        );
        RoleRouter::with_registry(cfg, registry, None)
    }

    fn analysis() -> ProjectAnalysis {
        ProjectAnalysis {
            name: "demo".to_string(),
            name_source: Default::default(),
            skipped_untracked: Vec::new(),
            root_dir: PathBuf::from("/tmp/demo"),
            project_type: ProjectType::Rust,
            description: String::new(),
            detected_modules: Vec::new(),
            root_entrypoints: Vec::new(),
            commands: ProjectCommands::default(),
            workspace_members: Vec::new(),
            rules: Vec::new(),
            detected_token_map: Default::default(),
            file_cache: None,
        }
    }

    fn subs() -> Vec<SubsystemInfo> {
        ["core", "api"]
            .iter()
            .map(|id| SubsystemInfo {
                id: id.to_string(),
                name: id.to_string(),
                summary: format!("deterministic {id}"),
                l1_path: format!("subsystems/{id}.md"),
                tags: vec![],
                entrypoints: vec![],
                key_files: vec![],
                files: vec![],
                key_symbols: vec![],
                symbols_digest: None,
                test_command: None,
                tokens: 0,
                parent: None,
                summary_source: ci_core::SummarySource::Heuristic,
                summary_model: None,
                needs_review: false,
            })
            .collect()
    }

    fn prompts() -> PromptTemplateRegistry {
        PromptTemplateRegistry::new("en")
    }

    #[test]
    fn enrich_none_role_is_skipped() {
        let router = RoleRouter::with_registry(Config::default(), ProviderRegistry::new(), None);
        let s = subs();
        let out = enrich_subsystems(&router, &prompts(), RoleName::Init, &analysis(), &s, None);
        assert_eq!(out, EnrichOutcome::Skipped);
        assert_eq!(s, subs());
    }

    #[test]
    fn enrich_merges_summaries_by_id() {
        let router = router_with(Ok(
            r#"{"subsystems":[{"id":"core","name":"Core","summary":"LLM core","tags":["rust"]},{"id":"ghost","name":"G","summary":"x","tags":[]}]}"#,
        ));
        let s = subs();
        let out = enrich_subsystems(&router, &prompts(), RoleName::Init, &analysis(), &s, None);
        assert_eq!(
            out,
            EnrichOutcome::Enriched {
                updates: vec![SummaryUpdate {
                    id: "core".to_string(),
                    name: Some("Core".to_string()),
                    summary: "LLM core".to_string(),
                    tags: Some(vec!["rust".to_string()]),
                }],
                model: "scripted".to_string(),
                missing: vec!["api".to_string()],
            }
        );
        let msg = cli_outcome_message(&out).unwrap();
        assert!(msg.contains("(empty): api."), "{msg}");
        // The subsystems themselves are never mutated.
        assert_eq!(s, subs());
    }

    #[test]
    fn enrich_provider_error_returns_failed_and_keeps_subsystems() {
        let router = router_with(Err("connection refused"));
        let s = subs();
        let out = enrich_subsystems(&router, &prompts(), RoleName::Init, &analysis(), &s, None);
        assert!(
            matches!(out, EnrichOutcome::Failed { ref warning, .. } if warning.contains("connection refused")),
            "{out:?}"
        );
        let msg = cli_outcome_message(&out).unwrap();
        assert!(msg.contains("(error): core, api."), "{msg}");
        assert_eq!(s, subs());
    }

    fn message_for(router: &RoleRouter, subsystems: &[SubsystemInfo]) -> String {
        let out = enrich_subsystems(
            router,
            &prompts(),
            RoleName::Init,
            &analysis(),
            subsystems,
            None,
        );
        cli_outcome_message(&out).unwrap()
    }

    /// Fails the way a provider over its time budget does, without saying so in the text.
    struct OverBudget;

    impl LlmProvider for OverBudget {
        fn complete(&self, _req: &LlmRequest) -> anyhow::Result<LlmResponse> {
            Err(anyhow::Error::new(crate::LlmExecutionError {
                message: "deadline exceeded".to_string(),
                retries: 0,
                schema_error: false,
                timed_out: true,
                budget_exceeded: false,
                empty_reply: false,
                tokens_in: 1,
            })
            .context("provider call"))
        }
        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities::default()
        }
        fn kind(&self) -> ModelKind {
            ModelKind::Command
        }
        fn alias(&self) -> &str {
            "scripted"
        }
    }

    #[test]
    fn enrich_reason_timeout_comes_from_error_metadata() {
        let mut router = router_with(Ok(""));
        router.register_provider("scripted", OverBudget);
        let msg = message_for(&router, &subs());
        assert!(msg.contains("(timeout): core, api."), "{msg}");
    }

    #[test]
    fn enrich_reason_ignores_the_word_timeout_in_an_error() {
        let router = router_with(Err("unknown field `timeout_ms`"));
        let msg = message_for(&router, &subs());
        assert!(msg.contains("(error): core, api."), "{msg}");
    }

    #[test]
    fn enrich_reason_blank_reply_is_empty() {
        let msg = message_for(&router_with(Ok(" \n ")), &subs());
        assert!(msg.contains("(empty): core, api."), "{msg}");
        let msg = message_for(&router_with(Ok("not json")), &subs());
        assert!(msg.contains("(error): core, api."), "{msg}");
    }

    #[test]
    fn enrich_message_lists_at_most_twenty_ids_before_the_cause() {
        let many: Vec<SubsystemInfo> = (0..23)
            .map(|i| SubsystemInfo {
                id: format!("s{i:02}"),
                ..subs().remove(0)
            })
            .collect();
        let ids: Vec<&str> = many.iter().take(20).map(|s| s.id.as_str()).collect();
        let listed = format!(
            "Left without a new description (error): {} and 3 more.",
            ids.join(", ")
        );
        let msg = message_for(&router_with(Err("boom\nraw reply")), &many);
        assert!(
            msg.starts_with(&format!(
                "LLM enrichment failed, keeping deterministic summaries. {listed} Cause: "
            )),
            "{msg}"
        );
        assert!(
            !msg.contains('\n') && msg.ends_with("boom raw reply"),
            "{msg}"
        );
    }

    #[test]
    fn enrich_agent_kind_returns_pending_package() {
        let mut cfg = Config::default();
        cfg.models.insert(
            "harness".to_string(),
            ModelConfig {
                kind: ModelKind::Agent,
                model: None,
                endpoint: None,
                command: None,
                timeout_ms: None,
                max_input_tokens: None,
            },
        );
        cfg.roles.init = vec!["harness".to_string()];
        let router = RoleRouter::new(cfg, None).unwrap();
        let s = subs();
        let out = enrich_subsystems(&router, &prompts(), RoleName::Init, &analysis(), &s, None);
        match out {
            EnrichOutcome::PendingAgent(pkg) => assert_eq!(pkg.role, RoleName::Init),
            other => panic!("expected PendingAgent, got {other:?}"),
        }
        assert_eq!(s, subs());
    }

    #[test]
    fn enrich_agent_kind_from_cli_falls_back_with_warning() {
        let pkg = crate::AgentWorkPackage {
            package_id: "pkg-h-init-1".to_string(),
            role: RoleName::Init,
            facts: serde_json::json!({}),
            instruction: String::new(),
            json_schema: crate::default_role_json_schema(RoleName::Init),
            alias: "h".to_string(),
            deep: false,
            agents_md: false,
            project_root: None,
        };
        let msg = cli_outcome_message(&EnrichOutcome::PendingAgent(Box::new(pkg))).unwrap();
        assert!(msg.contains("agent") && msg.contains("MCP"), "{msg}");
        assert_eq!(cli_outcome_message(&EnrichOutcome::Skipped), None);
    }
}
