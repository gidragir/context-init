//! `config init|show|path|validate` (D11).

use anyhow::{bail, Result};
use clap::{Args, Subcommand};
use colored::Colorize;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::ExitCode;
use toml_edit::{DocumentMut, Item, Table};

use ci_core::config::{Config, ConfigOrigin, StoragePaths};

use super::{GlobalArgs, OLLAMA_EXAMPLE};

#[derive(Args, Debug, Clone)]
pub struct ConfigArgs {
    #[command(subcommand)]
    pub command: ConfigCommand,
}

#[derive(Subcommand, Debug, Clone)]
pub enum ConfigCommand {
    /// Write a documented config template (global by default)
    #[command(after_help = OLLAMA_EXAMPLE)]
    Init {
        /// Write `<repo>/.context-init.toml` instead of the global config
        #[arg(long)]
        project: bool,
        /// Overwrite an existing file
        #[arg(long)]
        force: bool,
        /// Project directory (for --project)
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    /// Print the effective (merged) configuration, its source files and the origin of each key
    Show {
        /// Print JSON: {"sources": [...], "config": {...}, "origins": {...}}
        #[arg(long)]
        json: bool,
        /// Project directory
        #[arg(default_value = ".")]
        path: PathBuf,
    },
    /// Print config, storage and telemetry paths for a project
    Path {
        /// Project directory
        #[arg(default_value = ".")]
        path: PathBuf,
    },
    /// Check the configuration cascade; exit 1 listing every problem
    Validate {
        /// Project directory
        #[arg(default_value = ".")]
        path: PathBuf,
    },
}

pub fn run(global: &GlobalArgs, args: &ConfigArgs) -> Result<ExitCode> {
    match &args.command {
        ConfigCommand::Init {
            project,
            force,
            path,
        } => {
            let target = if *project {
                path.join(".context-init.toml")
            } else {
                StoragePaths::resolve(None)
                    .effective_global_config_path()
                    .to_path_buf()
            };
            if target.exists() && !force {
                bail!(
                    "{} already exists; pass --force to overwrite",
                    target.display()
                );
            }
            let written = Config::init_config_file(&target, *force)?;
            println!("Wrote {}", written.display());
            Ok(ExitCode::SUCCESS)
        }
        ConfigCommand::Show { json, path } => {
            let project = global.load_project(path, None)?;
            let sources = project.config.loaded_sources();
            let origins = project.config.key_origins()?;
            if *json {
                let out = serde_json::json!({
                    "sources": sources,
                    "config": project.config,
                    "origins": origins,
                });
                println!("{}", serde_json::to_string_pretty(&out)?);
            } else {
                println!("# sources (lowest priority first):");
                if sources.is_empty() {
                    println!("#   (none: built-in defaults)");
                }
                for src in sources {
                    println!("#   {}", src.display());
                }
                println!(
                    "# origin after each key: default < global < project < env < --config < cli"
                );
                print!("{}", annotate(&project.config.show_toml()?, &origins)?);
            }
            warn_disabled_llm(&project.config);
            Ok(ExitCode::SUCCESS)
        }
        ConfigCommand::Path { path } => {
            let project = global.load_project(path, None)?;
            print!(
                "{}",
                project
                    .storage_paths
                    .format_paths(Some(&project.project_id))
            );
            println!("storage: {}", project.config.storage.as_str());
            println!("knowledge_dir: {}", project.knowledge_dir.display());
            Ok(ExitCode::SUCCESS)
        }
        ConfigCommand::Validate { path } => {
            let project = global.load_project(path, None)?;
            let problems = project.config.lint();
            if problems.is_empty() {
                println!(
                    "{} configuration is valid ({} source file(s))",
                    "OK:".green().bold(),
                    project.config.loaded_sources().len()
                );
                return Ok(ExitCode::SUCCESS);
            }
            for p in &problems {
                println!("{} {p}", "error:".red().bold());
            }
            Ok(ExitCode::FAILURE)
        }
    }
}

/// Appends `# <origin>` to every key line of the shown TOML.
fn annotate(toml: &str, origins: &BTreeMap<String, ConfigOrigin>) -> Result<String> {
    fn walk(prefix: &str, table: &mut Table, origins: &BTreeMap<String, ConfigOrigin>) {
        for (key, item) in table.iter_mut() {
            let path = if prefix.is_empty() {
                key.get().to_string()
            } else {
                format!("{prefix}.{}", key.get())
            };
            match item {
                Item::Table(child) => walk(&path, child, origins),
                Item::Value(value) => {
                    if let Some(origin) = origins.get(&path) {
                        value
                            .decor_mut()
                            .set_suffix(format!("  # {}", origin.as_str()));
                    }
                }
                Item::None | Item::ArrayOfTables(_) => {}
            }
        }
    }
    let mut document: DocumentMut = toml.parse()?;
    walk("", document.as_table_mut(), origins);
    Ok(document.to_string())
}

fn warn_disabled_llm(config: &Config) {
    let roles: Vec<&str> = config
        .llm_disabled_roles()
        .iter()
        .map(|role| role.as_str())
        .collect();
    if !roles.is_empty() {
        eprintln!(
            "context-init: warning: no LLM for roles {}: their chain is \"none\"; define a model as [models.<alias>] and list it in [roles], or pass --model <alias>",
            roles.join(", ")
        );
    }
}
