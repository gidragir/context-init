//! `graph`: who calls a Rust function, what it calls and what a change can reach.

use anyhow::{bail, Result};
use clap::Args;
use std::{path::PathBuf, process::ExitCode};

use ci_core::analysis::graph::{render, GraphQuery, QueryMode, SymbolGraph};
use ci_core::analysis::scope::ScopeFilter;
use ci_mcp::pagination::{self, compute_query_hash, PaginationMeta};

use super::GlobalArgs;

#[derive(Args, Debug, Clone)]
pub struct GraphArgs {
    /// `name`, `Type::name` or `module::Type::name`
    pub symbol: String,
    /// Project directory
    #[arg(default_value = ".")]
    pub path: PathBuf,
    /// What to show
    #[arg(long, default_value = "callers", value_parser = ["callers", "callees", "impact"])]
    pub mode: String,
    /// Only declarations in files whose path ends with this
    #[arg(long)]
    pub file: Option<String>,
    /// Steps to follow, 1 to 5 [default: 1, for impact 2]
    #[arg(long, value_parser = clap::builder::RangedU64ValueParser::<usize>::new().range(1..=5))]
    pub depth: Option<usize>,
    /// Leave out matches less certain than this; 0.4 shows guesses by name
    #[arg(long, default_value_t = 0.60)]
    pub min_confidence: f64,
    /// Continue from the `next_cursor` of the previous page
    #[arg(long)]
    pub cursor: Option<String>,
}

pub fn run(global: &GlobalArgs, args: &GraphArgs) -> Result<ExitCode> {
    let cursor = args.cursor.as_deref();
    if cursor.is_some_and(|c| pagination::decode_cursor(c).is_none()) {
        bail!("Invalid --cursor value");
    }
    if args.path.is_file() {
        bail!("PATH {:?} is a file, not a project directory", args.path);
    }
    let project = global.load_project(&args.path, None)?;
    // `..` and absolute paths are refused by the query; a link out of the project is here.
    if let Some(file) = &args.file {
        let full = project.root.join(file).canonicalize();
        if full.is_ok_and(|full| !full.starts_with(&project.root)) {
            bail!("--file {file} points outside the project");
        }
    }
    let scope = ScopeFilter::build(&project.root, &project.config.scope)?;
    let index = project.load_l0_index().ok();
    let graph = SymbolGraph::build(&project.root, scope.files(), index.as_ref());
    let (mode, depth) = match args.mode.as_str() {
        "callees" => (QueryMode::Callees, 1),
        "impact" => (QueryMode::Impact, 2),
        _ => (QueryMode::Callers, 1),
    };
    let query = GraphQuery {
        symbol: args.symbol.clone(),
        file: args.file.clone(),
        mode,
        depth: args.depth.unwrap_or(depth),
        min_confidence: args.min_confidence,
    };
    let mut text = render(&graph, &query, &graph.query(&query)?);
    let top = project.root.ancestors().find(|d| d.join(".git").exists());
    let below = top.and_then(|top| project.root.strip_prefix(top).ok()?.to_str());
    if let Some(below) = below.filter(|b| !b.is_empty()) {
        text += &format!("searched only {below}, not the whole repository\n");
    }
    // The text is hashed too, so any argument that changes the answer changes the cursor.
    let meta = PaginationMeta {
        query_hash: Some(compute_query_hash(&[&args.symbol, &args.mode], &text)),
        remaining_sections: &[],
    };
    let budget = project.config.max_response_tokens;
    let page = pagination::paginate_content_with(&text, cursor, budget, false, &meta);
    let page = page.map_err(anyhow::Error::msg)?.rendered;
    println!("{}", page.trim_end().replace("files=[...]", "--file"));
    Ok(ExitCode::SUCCESS)
}
