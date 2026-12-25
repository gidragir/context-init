//! `search`: BM25 retrieval over the knowledge base, optionally reranked by the `search` role (D18).

use anyhow::Result;
use clap::Args;
use std::path::PathBuf;
use std::process::ExitCode;

use ci_mcp::handlers::DEFAULT_SEARCH_TOP_K;
use ci_mcp::ContextHandler;

use super::{router_for, telemetry_scope, GlobalArgs};

#[derive(Args, Debug, Clone)]
pub struct SearchArgs {
    /// Search terms or symbols
    pub query: String,
    /// Project directory
    #[arg(default_value = ".")]
    pub path: PathBuf,
    /// Maximum number of results
    #[arg(long, default_value_t = DEFAULT_SEARCH_TOP_K)]
    pub top_k: usize,
    /// Continue from the `next_cursor` of the previous page
    #[arg(long)]
    pub cursor: Option<String>,
}

pub fn run(global: &GlobalArgs, args: &SearchArgs) -> Result<ExitCode> {
    let project = global.load_project(&args.path, None)?;
    let router = router_for(&project)?;
    println!(
        "{}",
        ContextHandler::search_top_k(
            &project,
            &args.query,
            args.cursor.as_deref(),
            &router,
            args.top_k,
            global.compact,
            &telemetry_scope(&project)
        )?
    );
    Ok(ExitCode::SUCCESS)
}
