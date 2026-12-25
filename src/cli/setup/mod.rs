//! `setup <harness>`: user-level MCP registration plus a short rule/skill (D22).

pub mod harness;
pub mod merge;
pub mod remove;
pub mod rules;

use anyhow::{Context, Result};
use clap::Args;
use colored::Colorize;
use std::path::Path;
use std::process::ExitCode;

use ci_core::guidance::render_rule;
use ci_core::storage::now_rfc3339;

use harness::{is_installed, server_entry, spec, ConfigFormat, Harness, HomeDirs, RuleTarget};
use merge::{merge_json, merge_toml, PlannedWrite};
use remove::{plan_remove, RemovePlan};
use rules::upsert_marked_block;

#[derive(Args, Debug, Clone)]
pub struct SetupArgs {
    /// Harness to register with: antigravity, claude-code, claude-desktop, cursor,
    /// gemini-cli, codex, or `all` (every harness whose config directory exists)
    #[arg(value_parser = parse_target)]
    pub target: SetupTarget,
    /// Apply the changes (default: print the planned diff only)
    #[arg(long)]
    pub write: bool,
    /// Remove what an earlier `setup` wrote, instead of registering
    #[arg(long)]
    pub remove: bool,
}

#[derive(Debug, Clone, Copy)]
pub enum SetupTarget {
    All,
    One(Harness),
}

fn parse_target(s: &str) -> Result<SetupTarget, String> {
    if s.eq_ignore_ascii_case("all") {
        return Ok(SetupTarget::All);
    }
    <Harness as clap::ValueEnum>::from_str(s, true)
        .map(SetupTarget::One)
        .map_err(|_| {
            let names: Vec<&str> = Harness::ALL.iter().map(|h| h.name()).collect();
            format!(
                "unknown harness '{s}'; expected one of: all, {}",
                names.join(", ")
            )
        })
}

/// What `setup` would do for one harness.
pub struct SetupPlan {
    pub harness: Harness,
    pub writes: Vec<PlannedWrite>,
    /// Commands that install the plugin, for a harness that has one.
    pub plugin_commands: &'static [&'static str],
    /// Rule text to show the user when the harness keeps rules outside files.
    pub print_rule: Option<String>,
}

/// Computes all file changes for `h` in memory; nothing is written.
pub fn plan_setup(h: Harness, dirs: &HomeDirs, exe: &Path) -> Result<SetupPlan> {
    let rtk = ci_core::config::Config::load(Some(Path::new(".")), &Default::default())
        .map(|c| c.integrations.resolve_rtk_active())
        .unwrap_or_else(|_| ci_core::config::IntegrationsConfig::default().resolve_rtk_active());
    plan_setup_with_rtk(h, dirs, exe, rtk)
}

/// Computes all file changes for `h` in memory with an explicit RTK flag; nothing is written.
pub fn plan_setup_with_rtk(
    h: Harness,
    dirs: &HomeDirs,
    exe: &Path,
    rtk: bool,
) -> Result<SetupPlan> {
    let plugin_commands = plugin_commands(h);
    if !plugin_commands.is_empty() {
        return Ok(SetupPlan {
            harness: h,
            writes: Vec::new(),
            plugin_commands,
            print_rule: None,
        });
    }
    let spec = spec(h, dirs);
    let existing = std::fs::read_to_string(&spec.mcp_file).ok();
    let merged = match spec.format {
        ConfigFormat::Json => merge_json(existing.as_deref(), server_entry(h, exe)),
        ConfigFormat::Toml => merge_toml(existing.as_deref(), exe),
    }
    .with_context(|| format!("Cannot update {}", spec.mcp_file.display()))?;
    let mut writes = vec![PlannedWrite::new(spec.mcp_file.clone(), merged)?];
    let mut print_rule = None;
    let rule_text = render_rule(rtk);
    match spec.rule {
        RuleTarget::MarkedBlock(path) => {
            let current = std::fs::read_to_string(&path).ok();
            let updated = upsert_marked_block(current.as_deref(), &rule_text);
            writes.push(PlannedWrite::new(path, updated)?);
        }
        RuleTarget::PrintOnly => print_rule = Some(rule_text),
        RuleTarget::None => {}
    }
    Ok(SetupPlan {
        harness: h,
        writes,
        plugin_commands,
        print_rule,
    })
}

/// How to install the plugin, which replaces `setup` for these two agents.
fn plugin_commands(h: Harness) -> &'static [&'static str] {
    match h {
        Harness::ClaudeCode => &[
            "claude plugin marketplace add gidragir/context-init",
            "claude plugin install context-init@context-init",
        ],
        Harness::Antigravity => &[
            "git clone https://github.com/gidragir/context-init ~/.gemini/config/plugins/context-init",
        ],
        _ => &[],
    }
}

/// `YYYYMMDD-HHMMSS` (UTC) for backup names.
fn backup_stamp() -> String {
    let ts = now_rfc3339();
    format!(
        "{}{}{}-{}{}{}",
        &ts[0..4],
        &ts[5..7],
        &ts[8..10],
        &ts[11..13],
        &ts[14..16],
        &ts[17..19]
    )
}

pub fn run(args: &SetupArgs) -> Result<ExitCode> {
    let dirs = HomeDirs::from_env()?;
    let exe = std::env::current_exe().context("Cannot locate the context-init executable")?;
    let harnesses: Vec<Harness> = match args.target {
        SetupTarget::One(h) => vec![h],
        SetupTarget::All => Harness::ALL
            .into_iter()
            .filter(|h| is_installed(*h, &dirs))
            .collect(),
    };
    if harnesses.is_empty() {
        println!("No supported harness configuration directories found; nothing to set up.");
        return Ok(ExitCode::SUCCESS);
    }

    if args.remove {
        return run_remove(harnesses, &dirs, args.write);
    }

    // Plan every harness in memory first: an invalid config aborts before any write (M4).
    let plans: Vec<SetupPlan> = harnesses
        .into_iter()
        .map(|h| plan_setup(h, &dirs, &exe))
        .collect::<Result<_>>()?;

    let stamp = backup_stamp();
    for plan in plans {
        println!("{} {}", "==>".cyan().bold(), plan.harness.name().bold());
        for w in &plan.writes {
            if w.is_noop() {
                println!("   unchanged: {}", w.path.display());
                continue;
            }
            if args.write {
                match w.apply(&stamp)? {
                    Some(backup) => println!(
                        "   updated: {} (backup: {})",
                        w.path.display(),
                        backup.display()
                    ),
                    None => println!("   created: {}", w.path.display()),
                }
            } else {
                print!("{}", w.unified_diff());
            }
        }
        if !plan.plugin_commands.is_empty() {
            println!("   Install the plugin instead; `setup` writes nothing for it:");
            for command in plan.plugin_commands {
                println!("      {command}");
            }
            println!(
                "   To remove an earlier installation: context-init setup {} --remove --write",
                plan.harness.name()
            );
        }
        if plan.harness == Harness::GeminiCli {
            println!(
                "   {} ~/.gemini/GEMINI.md is also read by Antigravity.",
                "warning:".yellow()
            );
        }
        if let Some(rule) = &plan.print_rule {
            println!(
                "   Paste into {} → Settings → Rules → User Rules:\n{rule}",
                plan.harness.name()
            );
        }
    }
    if !args.write {
        println!("\nDry run: nothing was written. Re-run with --write to apply (originals are backed up).");
    }
    Ok(ExitCode::SUCCESS)
}

fn run_remove(harnesses: Vec<Harness>, dirs: &HomeDirs, write: bool) -> Result<ExitCode> {
    // As with setup, everything is planned before anything is written.
    let plans: Vec<RemovePlan> = harnesses
        .into_iter()
        .map(|h| plan_remove(h, dirs))
        .collect::<Result<_>>()?;

    let stamp = backup_stamp();
    for plan in plans {
        println!("{} {}", "==>".cyan().bold(), plan.harness.name().bold());
        if plan.writes.is_empty() && plan.deletes.is_empty() && plan.skipped.is_empty() {
            println!("   nothing to remove");
        }
        for w in &plan.writes {
            if !write {
                print!("{}", w.unified_diff());
            } else if let Some(backup) = w.apply(&stamp)? {
                println!(
                    "   updated: {} (backup: {})",
                    w.path.display(),
                    backup.display()
                );
            }
        }
        for path in &plan.deletes {
            if write {
                let backup = format!("{}.bak.{stamp}", path.display());
                std::fs::rename(path, &backup)
                    .with_context(|| format!("Failed to move {path:?} to {backup}"))?;
                println!("   delete: {} (backup: {backup})", path.display());
            } else {
                println!("   delete: {}", path.display());
            }
        }
        for (path, why) in &plan.skipped {
            println!("   kept: {} ({why})", path.display());
        }
    }
    if !write {
        println!("\nDry run: nothing was written. Re-run with --write to apply (originals are backed up).");
    }
    Ok(ExitCode::SUCCESS)
}
