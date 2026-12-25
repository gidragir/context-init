//! `mcp`: the global stdio MCP server (D21).

use anyhow::{Context, Result};
use clap::Args;
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Args, Debug, Clone)]
pub struct McpArgs {
    /// Fallback project root when a tool call names none and the client sends no roots
    #[arg(default_value = ".")]
    pub path: PathBuf,
    /// Refuse a call that names no project and has no client root, for agents
    /// that start the server outside the project
    #[arg(long, conflicts_with = "path")]
    pub require_path: bool,
}

pub fn run(args: &McpArgs) -> Result<ExitCode> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("Failed to start the Tokio runtime")?;
    let default_root = (!args.require_path).then_some(args.path.as_path());
    rt.block_on(ci_mcp::run_mcp_server(default_root, args.require_path))?;
    Ok(ExitCode::SUCCESS)
}
