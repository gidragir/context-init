//! `setup --remove`: takes back what `setup` wrote, and nothing else.

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

use super::harness::{spec, ConfigFormat, Harness, HomeDirs, RuleTarget};
use super::merge::{PlannedWrite, SERVER_NAME};
use super::rules::{BEGIN_MARKER, END_MARKER};

/// Every `SKILL.md` a released `setup claude-code` wrote (v0.3.0, v0.4.0,
/// v0.5.0 to v0.9.0, v0.10.0): the head of SHA-256 of the text without `rtk `.
/// Decimal, so that no hex run can spell a substring the neutrality check bans.
const RELEASED_SKILLS: [u64; 4] = [
    10993451441024870957,
    7622516728498431682,
    3334477485625783427,
    10455768731052631410,
];

/// What `setup --remove` would do for one harness.
pub struct RemovePlan {
    pub harness: Harness,
    pub writes: Vec<PlannedWrite>,
    pub deletes: Vec<PathBuf>,
    /// Ours, but left in place: the path and why.
    pub skipped: Vec<(PathBuf, String)>,
}

pub fn plan_remove(h: Harness, dirs: &HomeDirs) -> Result<RemovePlan> {
    let spec = spec(h, dirs);
    let mut plan = RemovePlan {
        harness: h,
        writes: Vec::new(),
        deletes: Vec::new(),
        skipped: Vec::new(),
    };

    if let Some(existing) = read(&spec.mcp_file)? {
        let removed = match spec.format {
            ConfigFormat::Json => remove_json(&existing),
            ConfigFormat::Toml => remove_toml(&existing),
        }
        .with_context(|| format!("Cannot update {}", spec.mcp_file.display()))?;
        if let Some(new) = removed {
            plan.write(dirs, spec.mcp_file.clone(), new)?;
        }
    }

    if let RuleTarget::MarkedBlock(path) = spec.rule {
        if let Some(new) = read(&path)?.and_then(|text| remove_marked_block(&text)) {
            if h == Harness::Antigravity && gemini_cli_is_registered(dirs)? {
                plan.skipped.push((
                    path,
                    "Gemini CLI, still registered, reads the same block".to_string(),
                ));
            } else {
                plan.write(dirs, path, new)?;
            }
        }
    }

    if h == Harness::ClaudeCode {
        let path = dirs.home.join(".claude/skills/context-init/SKILL.md");
        if let Some(text) = read(&path)? {
            if through_symlink(&path, dirs) {
                plan.skip_symlink(path);
            } else if is_released_skill(&text) {
                plan.deletes.push(path);
            } else {
                plan.skipped
                    .push((path, "changed since `setup` wrote it".to_string()));
            }
        }
    }
    Ok(plan)
}

impl RemovePlan {
    fn write(&mut self, dirs: &HomeDirs, path: PathBuf, new: String) -> Result<()> {
        if through_symlink(&path, dirs) {
            self.skip_symlink(path);
        } else {
            self.writes.push(PlannedWrite::new(path, new)?);
        }
        Ok(())
    }

    fn skip_symlink(&mut self, path: PathBuf) {
        self.skipped.push((
            path,
            "behind a symbolic link, edit it where it points".to_string(),
        ));
    }
}

fn read(path: &Path) -> Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("Failed to read {path:?}")),
    }
}

/// Whether the file, or a directory between it and the user's home or config
/// root, is a symbolic link.
fn through_symlink(path: &Path, dirs: &HomeDirs) -> bool {
    let roots = [Some(&dirs.home), Some(&dirs.config), dirs.app_data.as_ref()];
    path.ancestors()
        .take_while(|p| !roots.iter().flatten().any(|root| root.as_path() == *p))
        .any(Path::is_symlink)
}

fn gemini_cli_is_registered(dirs: &HomeDirs) -> Result<bool> {
    let path = spec(Harness::GeminiCli, dirs).mcp_file;
    Ok(match read(&path)? {
        // An unreadable config may still name us: keep the block.
        Some(text) => !matches!(remove_json(&text), Ok(None)),
        None => false,
    })
}

/// `None` — there was no entry of ours.
pub fn remove_json(existing: &str) -> Result<Option<String>> {
    if existing.trim().is_empty() {
        return Ok(None);
    }
    let mut root: serde_json::Value =
        serde_json::from_str(existing).context("existing config is not valid JSON")?;
    let removed = root
        .get_mut("mcpServers")
        .and_then(serde_json::Value::as_object_mut)
        // `shift_remove` keeps the order of the servers that stay.
        .and_then(|servers| servers.shift_remove(SERVER_NAME));
    if removed.is_none() {
        return Ok(None);
    }
    Ok(Some(format!("{}\n", serde_json::to_string_pretty(&root)?)))
}

/// `None` — there was no entry of ours.
pub fn remove_toml(existing: &str) -> Result<Option<String>> {
    let mut doc: toml_edit::DocumentMut = existing
        .parse()
        .context("existing config is not valid TOML")?;
    let removed = doc
        .get_mut("mcp_servers")
        .and_then(toml_edit::Item::as_table_like_mut)
        .and_then(|servers| servers.remove(SERVER_NAME));
    Ok(removed.map(|_| doc.to_string()))
}

/// The text without the marker-delimited block and the blank line `setup` put
/// before it; `None` when there is no block.
pub fn remove_marked_block(existing: &str) -> Option<String> {
    let start = existing.find(BEGIN_MARKER)?;
    let end = existing.find(END_MARKER)?;
    if start >= end {
        return None;
    }
    let before = &existing[..start];
    let after = &existing[end + END_MARKER.len()..];
    let after = after
        .strip_prefix("\r\n")
        .or_else(|| after.strip_prefix('\n'))
        .unwrap_or(after);
    if !after.is_empty() {
        return Some(format!("{before}{after}"));
    }
    let head = before.trim_end();
    Some(if head.is_empty() {
        String::new()
    } else {
        format!("{head}\n")
    })
}

/// Whether `text` is a `SKILL.md` a released `setup` wrote, unchanged.
pub fn is_released_skill(text: &str) -> bool {
    let normalized = text.replace("\r\n", "\n").replace("rtk ", "");
    let digest = Sha256::digest(normalized.as_bytes());
    let mut head = [0u8; 8];
    head.copy_from_slice(&digest[..8]);
    RELEASED_SKILLS.contains(&u64::from_be_bytes(head))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::setup::rules::upsert_marked_block;

    #[test]
    fn remove_json_takes_only_its_own_entry() {
        assert_eq!(remove_json("{\"mcpServers\": {\"a\": {}}}").unwrap(), None);
        assert_eq!(remove_json("{}").unwrap(), None);
        assert_eq!(remove_json("").unwrap(), None);
        let out = remove_json("{\"mcpServers\": {\"context-init\": {}}, \"k\": 1}")
            .unwrap()
            .unwrap();
        assert_eq!(out, "{\n  \"mcpServers\": {},\n  \"k\": 1\n}\n");
        assert!(remove_json("{bad").is_err());
    }

    #[test]
    fn remove_toml_keeps_comments_and_other_servers() {
        let text = "# mine\nmodel = \"o3\"\n\n[mcp_servers.other]\ncommand = \"o\"\n";
        assert_eq!(remove_toml(text).unwrap(), None);
        let with = format!("{text}\n[mcp_servers.context-init]\ncommand = \"c\"\n");
        assert_eq!(remove_toml(&with).unwrap().unwrap(), text);
    }

    #[test]
    fn remove_marked_block_undoes_an_append() {
        for original in ["", "# Mine\n", "a\n\nb\n"] {
            let with = upsert_marked_block(Some(original), "body");
            assert_eq!(remove_marked_block(&with).unwrap(), original);
        }
        assert_eq!(remove_marked_block("no block\n"), None);
    }

    #[test]
    fn released_skill_is_recognised_with_and_without_rtk() {
        let released = include_str!("../../../tests/fixtures/setup/skill-v0.9.0.md");
        assert!(is_released_skill(released));
        assert!(is_released_skill(&released.replace("rtk ", "")));
        assert!(is_released_skill(&released.replace('\n', "\r\n")));
        assert!(!is_released_skill(&format!("{released}extra\n")));
        assert!(!is_released_skill(""));
    }
}
