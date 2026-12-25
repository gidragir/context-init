//! `subsystems`: the L0 map, one subsystem per line.

use anyhow::Result;
use clap::Args;
use std::path::PathBuf;
use std::process::ExitCode;

use ci_mcp::ContextHandler;

use super::GlobalArgs;

#[derive(Args, Debug, Clone)]
pub struct SubsystemsArgs {
    /// Project directory
    #[arg(default_value = ".")]
    pub path: PathBuf,
}

pub fn run(global: &GlobalArgs, args: &SubsystemsArgs) -> Result<ExitCode> {
    let project = global.load_project(&args.path, None)?;
    let (summaries, _) = ContextHandler::subsystem_summaries(&project)?;
    if global.compact {
        println!("{}", serde_json::to_string(&summaries)?);
    } else {
        for s in &summaries {
            let summary = s.summary.split_whitespace().collect::<Vec<_>>().join(" ");
            println!(
                "{} ({} files, {} tokens): {summary}",
                s.id, s.file_count, s.tokens
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}
