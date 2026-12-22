//! Recovery of a knowledge base left with conflict markers by `git merge`, `git rebase` or
//! `git cherry-pick`.
//!
//! Everything the generator owns can be rendered again from the sources, so the only things
//! worth merging are the ones it cannot: the descriptions in the index and cards edited by
//! hand. [`ConflictedBase::read`] merges the two versions of the index entry by entry
//! against their common ancestor, [`ConflictedBase::resolve`] settles the cards; the regular
//! `update` then rebuilds the rest.

use crate::analysis::generator::{card_text_is_generated, commit_files, version_newer};
use crate::analysis::ProjectAnalysis;
use crate::git::{resolve_git_dir, GitBackend, SystemGitBackend};
use crate::storage::{has_conflict_markers, L0Index, SubsystemInfo, SummarySource};
use anyhow::{bail, Context, Result};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// One file as the common ancestor, the current branch and the incoming one have it.
#[derive(Debug, Default, Clone)]
struct Sides {
    base: Option<String>,
    ours: Option<String>,
    theirs: Option<String>,
}

/// Where the versions of a conflicted file are looked up in Git.
struct MergeSource {
    git: SystemGitBackend,
    root: PathBuf,
    /// Path of the knowledge base inside the repository, with a trailing slash.
    kb_prefix: String,
    /// `(ancestor, incoming)` commits of the operation in progress, if they are known.
    revs: Option<(String, String)>,
}

impl MergeSource {
    fn open(root: &Path, knowledge_dir: &Path, repo_prefix: &str) -> Option<Self> {
        let git = SystemGitBackend::new();
        let rel = knowledge_dir.strip_prefix(root).ok()?;
        let rel = crate::storage::normalize_path(rel);
        let top = root
            .ancestors()
            .find(|dir| dir.join(".git").exists())
            .unwrap_or(root);
        let revs = resolve_git_dir(top).and_then(|dir| {
            let commit = |name: &str| {
                let text = fs::read_to_string(dir.join(name)).ok()?;
                Some(text.lines().next()?.trim().to_string())
            };
            if let Some(theirs) = commit("MERGE_HEAD") {
                let base = git.merge_base(root, "HEAD", &theirs).ok()?;
                return Some((base, theirs));
            }
            let theirs = commit("REBASE_HEAD").or_else(|| commit("CHERRY_PICK_HEAD"))?;
            Some((format!("{theirs}^"), theirs))
        });
        Some(Self {
            git,
            root: root.to_path_buf(),
            kb_prefix: format!("{repo_prefix}{rel}/"),
            revs,
        })
    }

    fn at(&self, rev: &str, rel: &str) -> Option<String> {
        let path = format!("{}{rel}", self.kb_prefix);
        self.git.file_at(&self.root, rev, &path).ok().flatten()
    }

    /// Versions of the knowledge base file `rel`: the unmerged stages of the Git index, or
    /// the commits being merged when Git merged this file by itself or it was already added.
    fn sides(&self, rel: &str) -> Option<Sides> {
        let stages = Sides {
            base: self.at(":1", rel),
            ours: self.at(":2", rel),
            theirs: self.at(":3", rel),
        };
        if stages.ours.is_some() || stages.theirs.is_some() {
            return Some(stages);
        }
        let (base, theirs) = self.revs.as_ref()?;
        Some(Sides {
            base: self.at(base, rel),
            ours: self.at("HEAD", rel),
            theirs: self.at(theirs, rel),
        })
    }
}

/// Rebuilds both versions of a file from its conflict markers (the ancestor is only known
/// in the `diff3` style and is not used).
fn split_markers(text: &str) -> Sides {
    #[derive(PartialEq)]
    enum At {
        Common,
        Ours,
        Base,
        Theirs,
    }
    let (mut ours, mut theirs) = (String::new(), String::new());
    let mut at = At::Common;
    for line in text.split_inclusive('\n') {
        let marker = line.trim_end();
        match at {
            At::Common if marker.starts_with("<<<<<<< ") => at = At::Ours,
            At::Ours if marker.starts_with("|||||||") => at = At::Base,
            At::Ours | At::Base if marker == "=======" => at = At::Theirs,
            At::Theirs if marker.starts_with(">>>>>>> ") => at = At::Common,
            At::Common => {
                ours.push_str(line);
                theirs.push_str(line);
            }
            At::Ours => ours.push_str(line),
            At::Base => {}
            At::Theirs => theirs.push_str(line),
        }
    }
    Sides {
        base: None,
        ours: Some(ours),
        theirs: Some(theirs),
    }
}

/// A knowledge base with conflict markers and its merged index.
pub struct ConflictedBase {
    knowledge_dir: PathBuf,
    source: Option<MergeSource>,
    /// Cards with conflict markers, relative to the knowledge base.
    cards: Vec<String>,
    ours: L0Index,
    theirs: L0Index,
    /// The merged index: what `update` should take as the recorded one.
    pub index: L0Index,
    /// Entries changed on both sides.
    both: BTreeSet<String>,
    notes: Vec<String>,
}

/// Cards of the knowledge base that carry conflict markers, relative to `knowledge_dir`.
pub fn conflicted_cards(knowledge_dir: &Path) -> Vec<String> {
    let Ok(read) = fs::read_dir(knowledge_dir.join("subsystems")) else {
        return Vec::new();
    };
    let mut cards: Vec<String> = read
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|ext| ext == "md"))
        .filter(|e| marked(&e.path()))
        .map(|e| format!("subsystems/{}", e.file_name().to_string_lossy()))
        .collect();
    cards.sort();
    cards
}

fn marked(path: &Path) -> bool {
    fs::read(path).is_ok_and(|b| has_conflict_markers(&String::from_utf8_lossy(&b)))
}

impl ConflictedBase {
    /// Reads the conflicted knowledge base of the project at `root`; `None` when neither the
    /// index nor a card has conflict markers. Writes nothing.
    ///
    /// Fails while a source file still has conflict markers (the base would describe a tree
    /// that does not exist) and when neither side of the index can be read.
    pub fn read(root: &Path, knowledge_dir: &Path) -> Result<Option<Self>> {
        let index_path = knowledge_dir.join("L0_index.json");
        let index_marked = marked(&index_path);
        let cards = conflicted_cards(knowledge_dir);
        if !index_marked && cards.is_empty() {
            return Ok(None);
        }
        let snapshot = SystemGitBackend::new().repo_snapshot(root).ok();
        let source = snapshot
            .as_ref()
            .and_then(|s| MergeSource::open(root, knowledge_dir, &s.repo_prefix));
        if let Some(snapshot) = &snapshot {
            let unresolved: Vec<&str> = snapshot
                .status_entries
                .iter()
                .filter(|e| {
                    matches!(
                        e.status_code().as_str(),
                        "UU" | "AA" | "AU" | "UA" | "DU" | "UD"
                    )
                })
                .filter_map(|e| e.path.strip_prefix(snapshot.repo_prefix.as_str()))
                .filter(|p| !p.starts_with(".context-init/") && *p != "AGENTS.md")
                .filter(|p| marked(&root.join(p)))
                .collect();
            if !unresolved.is_empty() {
                bail!(
                    "resolve the merge conflict in the source files first, then rerun `context-init update --prune`: {}",
                    unresolved.join(", ")
                );
            }
        }

        let disk = fs::read_to_string(&index_path)
            .with_context(|| format!("Failed to read {index_path:?}"))?;
        let parse =
            |text: &Option<String>| text.as_deref().and_then(|t| L0Index::from_json_str(t).ok());
        let from_git = source.as_ref().and_then(|s| s.sides("L0_index.json"));
        let candidates = [from_git, Some(split_markers(&disk))];
        let Some((base, ours, theirs)) = candidates
            .into_iter()
            .flatten()
            .find_map(|s| Some((parse(&s.base), parse(&s.ours)?, parse(&s.theirs)?)))
        else {
            bail!(
                "cannot recover L0_index.json from the merge conflict: neither Git nor the conflict markers give two readable versions; restore it with `git checkout --ours -- <path>` and rerun `context-init update --prune`"
            );
        };
        let mut merged = Self {
            knowledge_dir: knowledge_dir.to_path_buf(),
            source,
            cards,
            index: ours.clone(),
            ours,
            theirs,
            both: BTreeSet::new(),
            notes: Vec::new(),
        };
        merged.merge_index(base.as_ref());
        Ok(Some(merged))
    }

    fn merge_index(&mut self, base: Option<&L0Index>) {
        fn entry<'a>(index: &'a L0Index, id: &str) -> Option<&'a SubsystemInfo> {
            index.subsystems.iter().find(|s| s.id == id)
        }
        let ids: BTreeSet<&str> = self
            .ours
            .subsystems
            .iter()
            .chain(&self.theirs.subsystems)
            .map(|s| s.id.as_str())
            .collect();
        let mut subsystems = Vec::with_capacity(ids.len());
        for id in ids {
            let old = base.and_then(|b| entry(b, id));
            let merged = match (entry(&self.ours, id), entry(&self.theirs, id)) {
                (Some(a), Some(b)) if a == b || old == Some(b) => Some(a.clone()),
                (Some(a), Some(b)) if old == Some(a) => Some(b.clone()),
                (Some(a), Some(b)) => {
                    self.both.insert(id.to_string());
                    let (merged, lost) = merge_description(old, a, b);
                    if lost {
                        self.notes.push(format!(
                            "both branches described `{id}` by hand; kept the current branch's text, the other one was: {}",
                            b.summary
                        ));
                    }
                    Some(merged)
                }
                // Deleted on one side: gone, unless the other side worked on it. What the
                // sources no longer have is then dropped by `--prune`.
                (Some(one), None) | (None, Some(one)) => (old != Some(one)).then(|| one.clone()),
                (None, None) => None,
            };
            subsystems.extend(merged);
        }
        self.index.subsystems = subsystems;
        if base.is_some_and(|b| b.description == self.ours.description) {
            self.index.description = self.theirs.description.clone();
        }
        // The newer stamp decides whether this binary may write the base at all.
        let version = |i: &L0Index| i.generator.as_ref().map(|g| g.version.clone());
        if let Some(theirs) = version(&self.theirs) {
            if version(&self.ours).is_none_or(|ours| version_newer(&theirs, &ours)) {
                self.index.generator = self.theirs.generator.clone();
            }
        }
    }

    /// Writes the merged index and settles the conflicted cards, given a detection of the
    /// resolved sources. Returns what the user should know, one line each.
    ///
    /// A generated card is removed (`update` renders it anew); one edited by hand in a single
    /// branch keeps that text; one edited in both is left with its markers for a person.
    pub fn resolve(
        mut self,
        analysis: &ProjectAnalysis,
        detected: &[SubsystemInfo],
    ) -> Result<Vec<String>> {
        // An entry changed on both sides describes the union of the two file sets. Recorded
        // as such, the merge itself does not count as a change of the subsystem.
        for sub in &mut self.index.subsystems {
            if !self.both.contains(&sub.id) {
                continue;
            }
            if let Some(fresh) = detected.iter().find(|d| d.id == sub.id) {
                sub.files = fresh.files.clone();
            }
        }

        let mut files: Vec<(PathBuf, String)> = Vec::new();
        let mut removals: Vec<PathBuf> = Vec::new();
        for rel in &self.cards {
            let path = self.knowledge_dir.join(rel);
            let sides = self
                .source
                .as_ref()
                .and_then(|s| s.sides(rel))
                .filter(|s| s.ours.is_some() && s.theirs.is_some())
                .or_else(|| fs::read_to_string(&path).ok().map(|t| split_markers(&t)))
                .unwrap_or_default();
            let edited = |text: Option<String>, index: &L0Index| {
                let text = text?;
                let analysis = ProjectAnalysis {
                    commands: index.commands.clone(),
                    ..analysis.clone()
                };
                let generated = index
                    .subsystems
                    .iter()
                    .find(|s| &s.l1_path == rel)
                    .is_some_and(|s| card_text_is_generated(&text, s, &analysis));
                (!generated).then_some(text)
            };
            match (
                edited(sides.ours, &self.ours),
                edited(sides.theirs, &self.theirs),
            ) {
                (None, None) => removals.push(path),
                (Some(text), None) | (None, Some(text)) => files.push((path, text)),
                (Some(a), Some(b)) if a == b => files.push((path, a)),
                (Some(_), Some(_)) => self.notes.push(format!(
                    "{rel} was edited by hand in both branches: resolve its conflict markers yourself"
                )),
            }
        }
        files.push((
            self.knowledge_dir.join("L0_index.json"),
            self.index.to_json_pretty()?,
        ));
        commit_files(&files)?;
        for path in removals {
            fs::remove_file(&path).with_context(|| format!("Failed to remove {path:?}"))?;
        }
        Ok(self.notes)
    }
}

/// Merges the description (name, summary, tags and their provenance) of an entry both sides
/// changed; the technical fields follow the sources anyway. The second value tells that a
/// hand-written description of `b` was dropped.
fn merge_description(
    old: Option<&SubsystemInfo>,
    a: &SubsystemInfo,
    b: &SubsystemInfo,
) -> (SubsystemInfo, bool) {
    let same = |x: &SubsystemInfo, y: &SubsystemInfo| {
        x.name == y.name
            && x.summary == y.summary
            && x.tags == y.tags
            && x.summary_source == y.summary_source
            && x.summary_model == y.summary_model
    };
    let rank = |s: &SubsystemInfo| match s.summary_source {
        SummarySource::Heuristic => 0,
        SummarySource::Llm => 1,
        SummarySource::Agent => 2,
        SummarySource::Manual => 3,
    };
    let take_b = if same(a, b) || old.is_some_and(|o| same(o, b)) {
        false
    } else if old.is_some_and(|o| same(o, a)) {
        true
    } else {
        rank(b) > rank(a)
    };
    let lost = !take_b
        && !same(a, b)
        && !old.is_some_and(|o| same(o, b))
        && b.summary_source == SummarySource::Manual;
    let mut merged = a.clone();
    if take_b {
        merged.name = b.name.clone();
        merged.summary = b.summary.clone();
        merged.tags = b.tags.clone();
        merged.summary_source = b.summary_source;
        merged.summary_model = b.summary_model.clone();
        merged.needs_review = b.needs_review;
    }
    (merged, lost)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers_split_into_both_versions() {
        for middle in ["", "||||||| base\nold\n"] {
            let text = format!("a\n<<<<<<< HEAD\nours\n{middle}=======\ntheirs\n>>>>>>> b\nz\n");
            let sides = split_markers(&text);
            assert_eq!(sides.ours.as_deref(), Some("a\nours\nz\n"));
            assert_eq!(sides.theirs.as_deref(), Some("a\ntheirs\nz\n"));
        }
    }
}
