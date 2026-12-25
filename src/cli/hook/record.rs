//! The navigation log of `hook guard`. It never changes what the guard answers.

use std::path::Path;

use ci_core::config::{CliOverrides, Config};
use ci_core::storage::now_rfc3339;
use ci_core::telemetry::navigation::{
    short_hash, NavigationEvent, NavigationLog, NAVIGATION_SCHEMA_VERSION,
};
use ci_mcp::ResolvedProject;

use super::event::{Agent, AgentRole, ToolEvent};
use super::guard::Access;

pub(super) fn enabled(cwd: Option<&Path>) -> bool {
    Config::load(cwd, &CliOverrides::default()).is_ok_and(|c| c.telemetry.enabled)
}

pub(super) fn record(event: &ToolEvent, root: &Path, accesses: &[Access]) {
    if accesses.is_empty() || !enabled(Some(root)) {
        return;
    }
    let Ok(project) = ResolvedProject::load(root.to_path_buf()) else {
        return;
    };
    let timestamp = now_rfc3339();
    // Without an id from the agent, the moment and the process still tell calls apart.
    let call = event.call.clone().unwrap_or_else(|| {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        format!("{nanos}:{}", std::process::id())
    });
    let session = format!(
        "{}:{}",
        event.session.as_deref().unwrap_or(""),
        event.subagent.as_deref().unwrap_or("")
    );
    let events: Vec<NavigationEvent> = accesses
        .iter()
        .map(|access| NavigationEvent {
            schema_version: NAVIGATION_SCHEMA_VERSION,
            timestamp: timestamp.clone(),
            project_id_hash: short_hash(&project.project_id),
            harness: match event.agent {
                Agent::Claude => "claude-code",
                Agent::Antigravity => "antigravity",
            }
            .to_string(),
            session: short_hash(&session),
            call: short_hash(&call),
            agent_role: match event.role {
                AgentRole::Main => "main",
                AgentRole::Subagent => "subagent",
                AgentRole::Unknown => "unknown",
            }
            .to_string(),
            agent_type: event.agent_type.clone(),
            action: access.action,
            decision: access.decision,
            target: access
                .rel_path
                .as_deref()
                .map(|rel| short_hash(&format!("{}:{rel}", project.project_id))),
            lines: access.lines,
            covered: access.covered,
            binary_version: env!("CARGO_PKG_VERSION").to_string(),
        })
        .collect();
    let _ = NavigationLog::new(&project.storage_paths.telemetry_dir).append(&events);
}
