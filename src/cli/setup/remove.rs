//! `setup --remove`: takes back what `setup` wrote, and nothing else.

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

use super::harness::{spec, ConfigFormat, Harness, HomeDirs, RuleTarget};
use super::merge::{PlannedWrite, SERVER_NAME};
use super::rules::{marker_lines, BEGIN_MARKER, END_MARKER};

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
        match read(&path)?.map(|text| remove_marked_block(&text)) {
            Some(Removal::Removed(new)) => {
                if h == Harness::Antigravity && gemini_cli_is_registered(dirs)? {
                    plan.skipped.push((
                        path,
                        "Gemini CLI, still registered, reads the same block".to_string(),
                    ));
                } else {
                    plan.write(dirs, path, new)?;
                }
            }
            Some(Removal::Ambiguous) => plan.skipped.push((
                path,
                "its context-init markers do not form one block, remove it by hand".to_string(),
            )),
            Some(Removal::Absent) | None => {}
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
    let Some(removed) = removed else {
        return Ok(None);
    };
    if let Some(table) = removed.as_table() {
        keep_comments(&mut doc, table);
    }
    Ok(Some(doc.to_string()))
}

/// `toml_edit` files the comments above a header under its table. Moves those of
/// a removed table to the next one, or to the end of the file.
fn keep_comments(doc: &mut toml_edit::DocumentMut, removed: &toml_edit::Table) {
    let Some(prefix) = removed.decor().prefix().and_then(|p| p.as_str()) else {
        return;
    };
    if !prefix.contains('#') {
        return;
    }
    let prefix = prefix.to_string();
    let mut next = None;
    let after = removed.position();
    for_each_table(doc.as_table_mut(), &mut |table| {
        let position = table.position();
        if position > after && (next.is_none() || position < next) {
            next = position;
        }
    });
    if next.is_some() {
        for_each_table(doc.as_table_mut(), &mut |table| {
            if table.position() == next {
                let own = table
                    .decor()
                    .prefix()
                    .and_then(|p| p.as_str())
                    .unwrap_or("\n");
                let joined = format!("{prefix}{own}");
                table.decor_mut().set_prefix(joined);
            }
        });
    } else {
        let trailing = doc.trailing().as_str().unwrap_or("").to_string();
        doc.set_trailing(format!("{prefix}{trailing}"));
    }
}

fn for_each_table(table: &mut toml_edit::Table, f: &mut dyn FnMut(&mut toml_edit::Table)) {
    for (_, item) in table.iter_mut() {
        match item {
            toml_edit::Item::Table(child) => {
                f(child);
                for_each_table(child, f);
            }
            toml_edit::Item::ArrayOfTables(array) => {
                for child in array.iter_mut() {
                    f(child);
                    for_each_table(child, f);
                }
            }
            _ => {}
        }
    }
}

/// What removing the marker-delimited block would do to a rules file.
#[derive(Debug, PartialEq, Eq)]
pub enum Removal {
    Absent,
    /// The text without the block and the blank line `setup` put before it.
    Removed(String),
    /// Marker lines that do not form exactly one block: nothing may be deleted.
    Ambiguous,
}

pub fn remove_marked_block(existing: &str) -> Removal {
    let begins = marker_lines(existing, BEGIN_MARKER);
    let ends = marker_lines(existing, END_MARKER);
    match (begins.as_slice(), ends.as_slice()) {
        ([], []) => Removal::Absent,
        (&[start], &[end]) if start < end => Removal::Removed(cut(existing, start, end)),
        _ => Removal::Ambiguous,
    }
}

fn cut(existing: &str, start: usize, end: usize) -> String {
    let before = &existing[..start];
    let after = &existing[end + END_MARKER.len()..];
    let after = after
        .strip_prefix("\r\n")
        .or_else(|| after.strip_prefix('\n'))
        .unwrap_or(after);
    if !after.is_empty() {
        return format!("{before}{after}");
    }
    let head = before.trim_end();
    if head.is_empty() {
        String::new()
    } else {
        format!("{head}\n")
    }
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
            assert_eq!(
                remove_marked_block(&with),
                Removal::Removed(original.to_string())
            );
        }
        assert_eq!(remove_marked_block("no block\n"), Removal::Absent);
    }

    #[test]
    fn remove_marked_block_never_takes_text_it_cannot_attribute() {
        // A marker quoted in prose is not a marker.
        let prose = format!("Text between `{BEGIN_MARKER}` and\nmy own rule.\n");
        assert_eq!(remove_marked_block(&prose), Removal::Absent);
        let with = upsert_marked_block(Some(&prose), "body");
        assert_eq!(remove_marked_block(&with), Removal::Removed(prose));
        // An orphan or repeated marker line: nobody knows where the block is.
        for text in [
            format!("{BEGIN_MARKER}\nmine\n"),
            format!("{END_MARKER}\nmine\n{BEGIN_MARKER}\n"),
            format!("{BEGIN_MARKER}\nmine\n{BEGIN_MARKER}\nbody\n{END_MARKER}\n"),
        ] {
            assert_eq!(remove_marked_block(&text), Removal::Ambiguous, "{text:?}");
        }
        let crlf = format!("a\r\n\r\n{BEGIN_MARKER}\r\nx\r\n{END_MARKER}\r\nb\r\n");
        assert_eq!(
            remove_marked_block(&crlf),
            Removal::Removed("a\r\n\r\nb\r\n".to_string())
        );
    }

    #[test]
    fn remove_toml_keeps_the_comments_above_our_table() {
        let ours = "# keep me\n[mcp_servers.context-init]\ncommand = \"c\"\n";
        for (before, after) in [
            ("model = \"o3\"\n\n", "\n[profiles.x]\na = 1\n"),
            ("[mcp_servers.other]\ncommand = \"o\"\n\n", ""),
        ] {
            let out = remove_toml(&format!("{before}{ours}{after}"))
                .unwrap()
                .unwrap();
            assert!(out.contains("# keep me"), "{out}");
            assert!(!out.contains("context-init"), "{out}");
            out.parse::<toml_edit::DocumentMut>().unwrap();
        }
    }

    #[test]
    fn released_skill_is_recognised_with_and_without_rtk() {
        // A Windows checkout may give the fixture CRLF endings.
        let released =
            include_str!("../../../tests/fixtures/setup/skill-v0.9.0.md").replace("\r\n", "\n");
        let released = released.as_str();
        assert!(is_released_skill(released));
        assert!(is_released_skill(&released.replace("rtk ", "")));
        assert!(is_released_skill(&released.replace('\n', "\r\n")));
        assert!(!is_released_skill(&format!("{released}extra\n")));
        assert!(!is_released_skill(""));
    }
}
