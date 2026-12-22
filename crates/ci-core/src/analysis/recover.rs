//! Recovery of a knowledge base left with conflict markers by `git merge`, `git rebase` or
//! `git cherry-pick`.
//!
//! Everything the generator owns can be rendered again from the sources, so the only things
//! worth merging are the ones it cannot: the descriptions in the index and cards edited by
//! hand. [`ConflictedBase::read`] merges the two versions of a marked index entry by entry
//! against their common ancestor (a healthy index is taken as it is),
//! [`ConflictedBase::resolve`] settles the cards; the regular `update` then rebuilds the rest.

use crate::analysis::generator::{
    classify_card, commit_files, render_card_for, version_newer, GitCtx, Ownership,
};
use crate::analysis::subsystems::{build_deterministic, GENERATED_SUMMARY_PREFIXES};
use crate::analysis::{repo_knowledge_subpath, ProjectAnalysis};
use crate::git::{resolve_git_dir, GitBackend, RepoGitSnapshot, SystemGitBackend};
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
    /// Path of the knowledge base inside the repository, with a trailing slash; empty when
    /// only files of the repository are looked up.
    kb_prefix: String,
    /// `(ancestor, incoming)` commits of the operation in progress; the ancestor may be
    /// unknown (unrelated histories).
    revs: Option<(Option<String>, String)>,
    /// Paths with unmerged stages, relative to the repository root.
    unmerged: BTreeSet<String>,
}

impl MergeSource {
    fn open(root: &Path, knowledge_dir: &Path, snapshot: &RepoGitSnapshot) -> Option<Self> {
        let rel = knowledge_dir.strip_prefix(root).ok()?;
        let rel = crate::storage::normalize_path(rel);
        let mut source = Self::of_repository(root, snapshot);
        source.kb_prefix = format!("{}{rel}/", snapshot.repo_prefix);
        Some(source)
    }

    /// A source without a knowledge base: central storage keeps it outside the repository.
    fn of_repository(root: &Path, snapshot: &RepoGitSnapshot) -> Self {
        let git = SystemGitBackend::new();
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
                return Some((git.merge_base(root, "HEAD", &theirs).ok(), theirs));
            }
            // Git leaves `REBASE_HEAD` behind after a finished rebase.
            let rebasing = ["rebase-merge", "rebase-apply"]
                .iter()
                .any(|name| dir.join(name).is_dir());
            let theirs = commit("CHERRY_PICK_HEAD")
                .or_else(|| commit("REBASE_HEAD").filter(|_| rebasing))?;
            Some((Some(format!("{theirs}^")), theirs))
        });
        Self {
            git,
            root: root.to_path_buf(),
            kb_prefix: String::new(),
            revs,
            unmerged: snapshot
                .status_entries
                .iter()
                .filter(|e| e.is_unmerged())
                .map(|e| e.path.clone())
                .collect(),
        }
    }

    /// File `path` of the repository in `rev`.
    fn file_at(&self, rev: &str, path: &str) -> Option<String> {
        self.git.file_at(&self.root, rev, path).ok().flatten()
    }

    fn at(&self, rev: &str, rel: &str) -> Option<String> {
        self.file_at(rev, &format!("{}{rel}", self.kb_prefix))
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
            base: base.as_ref().and_then(|base| self.at(base, rel)),
            ours: self.at("HEAD", rel),
            theirs: self.at(theirs, rel),
        })
    }

    /// Whether file `path` of the repository was committed with marker text in `rev`.
    fn marked_at(&self, rev: &str, path: &str) -> bool {
        self.file_at(rev, path)
            .is_some_and(|text| has_conflict_markers(&text))
    }

    /// Whether the index was committed with marker text in `rev`.
    fn index_marked_at(&self, rev: &str) -> bool {
        self.marked_at(rev, &format!("{}L0_index.json", self.kb_prefix))
    }

    /// Versions of card `rel` to merge, when Git has both. Once the base itself has been
    /// committed with conflict markers, a marked text in Git is not a version of anything.
    fn card_sides(&self, rel: &str) -> Option<Sides> {
        let sides = self.sides(rel)?;
        let (ours, theirs) = (sides.ours.as_deref()?, sides.theirs.as_deref()?);
        let base_committed_marked = self.index_marked_at("HEAD")
            || self
                .revs
                .as_ref()
                .is_some_and(|(_, rev)| self.index_marked_at(rev));
        let unusable =
            base_committed_marked && [ours, theirs].into_iter().any(has_conflict_markers);
        (!unusable).then_some(sides)
    }

    /// Whether the marker text in card `rel` is a conflict rather than what was committed.
    fn card_in_conflict(&self, rel: &str, index_marked: bool) -> bool {
        // The whole conflicted base was committed: what `HEAD` holds is the conflict itself.
        if index_marked && self.index_marked_at("HEAD") {
            return true;
        }
        self.file_in_conflict(&format!("{}{rel}", self.kb_prefix), index_marked)
    }

    /// Whether the marker text in file `path` of the repository is a conflict: the file is
    /// unmerged, or there is a merge to speak of (an operation in progress, or `merging`
    /// known from elsewhere) and neither side of it was committed with that text.
    fn file_in_conflict(&self, path: &str, merging: bool) -> bool {
        if self.unmerged.contains(path) {
            return true;
        }
        if !merging && self.revs.is_none() {
            return false;
        }
        !self.marked_at("HEAD", path)
            && !self
                .revs
                .as_ref()
                .is_some_and(|(_, theirs)| self.marked_at(theirs, path))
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

/// The versions of the index around a conflict.
struct IndexSides {
    base: Option<L0Index>,
    ours: L0Index,
    theirs: L0Index,
}

impl IndexSides {
    fn parse(sides: Sides) -> Option<Self> {
        let parse = |text: Option<String>| L0Index::from_json_str(&text?).ok();
        Some(Self {
            base: parse(sides.base),
            ours: parse(sides.ours)?,
            theirs: parse(sides.theirs)?,
        })
    }
}

/// The header fields of a card that differ from its index entry: written by someone else than
/// the generator, so `update` keeps them.
#[derive(Debug, Default, Clone, PartialEq)]
struct Overrides {
    name: Option<String>,
    summary: Option<String>,
    tags: Option<Vec<String>>,
}

impl Overrides {
    fn apply(&self, sub: &SubsystemInfo) -> SubsystemInfo {
        let mut shown = sub.clone();
        if let Some(name) = &self.name {
            shown.name = name.clone();
        }
        if let Some(summary) = &self.summary {
            shown.summary = summary.clone();
        }
        if let Some(tags) = &self.tags {
            shown.tags = tags.clone();
        }
        shown
    }
}

/// One version of a card.
struct Version {
    text: String,
    /// `None` when the card was edited by hand (or there is no index entry to tell).
    header: Option<Overrides>,
}

impl Version {
    /// Classifies card `rel` against the entry and the commands of its own index version.
    /// A missing card needs nothing to be kept.
    fn of(
        text: Option<String>,
        rel: &str,
        index: Option<&L0Index>,
        analysis: &ProjectAnalysis,
    ) -> Self {
        let Some(text) = text else {
            return Self {
                text: String::new(),
                header: Some(Overrides::default()),
            };
        };
        let header = index.and_then(|index| {
            let entry = index.subsystems.iter().find(|s| s.l1_path == rel)?;
            let analysis = ProjectAnalysis {
                commands: index.commands.clone(),
                ..analysis.clone()
            };
            match classify_card(Some(&text), &[(entry, &analysis)]) {
                Ownership::Generated => Some(Overrides::default()),
                Ownership::GeneratedWithHeader(header) => Some(Overrides {
                    name: (header.name != entry.name).then_some(header.name),
                    summary: (header.summary != entry.summary).then_some(header.summary),
                    tags: (header.tags != entry.tags).then_some(header.tags),
                }),
                Ownership::Edited => None,
            }
        });
        Self { text, header }
    }
}

/// What to do with a card in conflict.
#[derive(Debug, PartialEq)]
enum Verdict {
    /// Render it from the merged entry with these header fields; none at all means the card
    /// is generator output and can be removed for `update` to render it anew.
    Render(Overrides),
    /// This text, as is.
    Keep(String),
    /// Leave the markers: a person wrote both versions.
    Leave,
}

/// Decides on card `rel` from its versions; every header text that is dropped goes to `notes`.
fn settle(
    rel: &str,
    base: Option<&Version>,
    ours: &Version,
    theirs: &Version,
    notes: &mut Vec<String>,
) -> Verdict {
    let old = base.and_then(|b| b.header.as_ref());
    // Edited against a header the other side wrote since the ancestor: both are a person's.
    let beside_edit = |edited: &Version, header: &Overrides| {
        if *header != Overrides::default() && old != Some(header) {
            Verdict::Leave
        } else {
            Verdict::Keep(edited.text.clone())
        }
    };
    match (&ours.header, &theirs.header) {
        (Some(a), Some(b)) => Verdict::Render(Overrides {
            name: merge_override(
                old.map(|o| &o.name),
                &a.name,
                &b.name,
                (rel, "name"),
                String::clone,
                notes,
            ),
            summary: merge_override(
                old.map(|o| &o.summary),
                &a.summary,
                &b.summary,
                (rel, "summary"),
                String::clone,
                notes,
            ),
            tags: merge_override(
                old.map(|o| &o.tags),
                &a.tags,
                &b.tags,
                (rel, "tags"),
                |tags| tags.join(", "),
                notes,
            ),
        }),
        (None, Some(header)) => beside_edit(ours, header),
        (Some(header), None) => beside_edit(theirs, header),
        (None, None) => {
            let base = base.map(|b| b.text.as_str());
            three_way(base, ours.text.as_str(), theirs.text.as_str())
                .map_or(Verdict::Leave, |text| Verdict::Keep(text.to_string()))
        }
    }
}

/// Merges one header override: in a conflict an override beats none, and of two different
/// ones the current branch's stays.
fn merge_override<T: PartialEq + Clone>(
    base: Option<&Option<T>>,
    ours: &Option<T>,
    theirs: &Option<T>,
    (rel, field): (&str, &str),
    show: impl Fn(&T) -> String,
    notes: &mut Vec<String>,
) -> Option<T> {
    if let Some(merged) = three_way(base, ours, theirs) {
        return merged.clone();
    }
    if let (Some(_), Some(dropped)) = (ours, theirs) {
        notes.push(format!(
            "both branches changed the {field} in {rel}; kept the current branch's, dropped: {}",
            show(dropped)
        ));
    }
    ours.clone().or_else(|| theirs.clone())
}

/// A knowledge base with conflict markers and the index to continue from.
pub struct ConflictedBase {
    knowledge_dir: PathBuf,
    source: Option<MergeSource>,
    /// Ids of the subsystems whose cards are in conflict.
    cards: Vec<String>,
    /// `None` when the index on disk is healthy and Git has no readable versions of it.
    sides: Option<IndexSides>,
    /// The index on disk has conflict markers, so the merged one has to be written.
    index_marked: bool,
    /// What `update` should take as the recorded index: the merged one, or the one on disk.
    pub index: L0Index,
    /// Entries changed on both sides.
    both: BTreeSet<String>,
    notes: Vec<String>,
}

/// Path of the card of subsystem `id`, relative to the knowledge base.
fn card_rel(id: &str) -> String {
    format!("subsystems/{id}.md")
}

fn marked(path: &Path) -> bool {
    fs::read(path).is_ok_and(|b| has_conflict_markers(&String::from_utf8_lossy(&b)))
}

/// Ids of the cards with marker text on disk, sorted.
fn marked_cards(knowledge_dir: &Path) -> Vec<String> {
    let Ok(read) = fs::read_dir(knowledge_dir.join("subsystems")) else {
        return Vec::new();
    };
    let mut ids: Vec<String> = read
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|ext| ext == "md") && marked(p))
        .filter_map(|p| Some(p.file_stem()?.to_string_lossy().into_owned()))
        .collect();
    ids.sort();
    ids
}

/// Drops the cards whose marker text is not a conflict but their content.
fn retain_conflicted(ids: &mut Vec<String>, source: Option<&MergeSource>, index_marked: bool) {
    ids.retain(|id| match source {
        Some(source) => source.card_in_conflict(&card_rel(id), index_marked),
        None => index_marked,
    });
}

/// The `marked` cards that are in conflict, as Git sees the repository at `root` now.
fn in_conflict(root: &Path, knowledge_dir: &Path, mut marked_ids: Vec<String>) -> Vec<String> {
    if !marked_ids.is_empty() {
        let source = SystemGitBackend::new()
            .repo_snapshot(root)
            .ok()
            .and_then(|snapshot| MergeSource::open(root, knowledge_dir, &snapshot));
        let index_marked = marked(&knowledge_dir.join("L0_index.json"));
        retain_conflicted(&mut marked_ids, source.as_ref(), index_marked);
    }
    marked_ids
}

/// Ids of the subsystems whose cards have an unresolved merge conflict, sorted.
pub fn conflicted_cards(root: &Path, knowledge_dir: &Path) -> Vec<String> {
    in_conflict(root, knowledge_dir, marked_cards(knowledge_dir))
}

/// Whether the marker text in file `rel` of the project at `root` is an unresolved merge
/// conflict; never outside Git.
pub(crate) fn project_file_in_conflict(root: &Path, rel: &str) -> bool {
    let Ok(snapshot) = SystemGitBackend::new().repo_snapshot(root) else {
        return false;
    };
    let path = format!("{}{rel}", snapshot.repo_prefix);
    MergeSource::of_repository(root, &snapshot).file_in_conflict(&path, false)
}

/// Whether the card of subsystem `id` has an unresolved merge conflict.
pub fn card_in_conflict(root: &Path, knowledge_dir: &Path, id: &str) -> bool {
    let ids = if marked(&knowledge_dir.join(card_rel(id))) {
        vec![id.to_string()]
    } else {
        Vec::new()
    };
    !in_conflict(root, knowledge_dir, ids).is_empty()
}

impl ConflictedBase {
    /// Reads the conflicted knowledge base of the project at `root`; `None` when neither the
    /// index nor a card is in conflict. Writes nothing.
    ///
    /// Fails while a source file still has conflict markers (the base would describe a tree
    /// that does not exist), when neither side of a marked index can be read and when an
    /// unmarked index does not parse.
    pub fn read(root: &Path, knowledge_dir: &Path) -> Result<Option<Self>> {
        let index_path = knowledge_dir.join("L0_index.json");
        let index_marked = marked(&index_path);
        let mut cards = marked_cards(knowledge_dir);
        if !index_marked && cards.is_empty() {
            return Ok(None);
        }
        let snapshot = SystemGitBackend::new().repo_snapshot(root).ok();
        let source = snapshot
            .as_ref()
            .and_then(|s| MergeSource::open(root, knowledge_dir, s));
        retain_conflicted(&mut cards, source.as_ref(), index_marked);
        if !index_marked && cards.is_empty() {
            return Ok(None);
        }
        if let Some(snapshot) = &snapshot {
            let unresolved: Vec<&str> = snapshot
                .status_entries
                .iter()
                .filter(|e| e.is_unmerged())
                .filter_map(|e| e.path.strip_prefix(snapshot.repo_prefix.as_str()))
                .filter(|p| repo_knowledge_subpath(p).is_none() && *p != "AGENTS.md")
                .filter(|p| marked(&root.join(p)))
                .collect();
            if !unresolved.is_empty() {
                bail!(
                    "resolve the merge conflict in the source files first, then rerun `context-init update --prune`: {} (a file that is already resolved and has marker text on purpose needs `git add`)",
                    unresolved.join(", ")
                );
            }
        }

        let disk = fs::read_to_string(&index_path)
            .with_context(|| format!("Failed to read {index_path:?}"))?;
        let from_git = source
            .as_ref()
            .and_then(|s| s.sides("L0_index.json"))
            .and_then(IndexSides::parse);
        let (index, sides) = if index_marked {
            let Some(sides) = from_git.or_else(|| IndexSides::parse(split_markers(&disk))) else {
                bail!(
                    "cannot recover L0_index.json from the merge conflict: neither Git nor the conflict markers give two readable versions; restore it with `git checkout --ours -- <path>` and rerun `context-init update --prune`"
                );
            };
            (sides.ours.clone(), Some(sides))
        } else {
            (L0Index::from_json_str(&disk)?, from_git)
        };
        let mut merged = Self {
            knowledge_dir: knowledge_dir.to_path_buf(),
            source,
            cards,
            sides,
            index_marked,
            index,
            both: BTreeSet::new(),
            notes: Vec::new(),
        };
        if index_marked {
            merged.merge_index();
        }
        Ok(Some(merged))
    }

    fn merge_index(&mut self) {
        let Some(IndexSides { base, ours, theirs }) = &self.sides else {
            return;
        };
        let base = base.as_ref();
        fn entry<'a>(index: &'a L0Index, id: &str) -> Option<&'a SubsystemInfo> {
            index.subsystems.iter().find(|s| s.id == id)
        }
        let ids: BTreeSet<&str> = ours
            .subsystems
            .iter()
            .chain(&theirs.subsystems)
            .map(|s| s.id.as_str())
            .collect();
        let mut subsystems = Vec::with_capacity(ids.len());
        for id in ids {
            let old = base.and_then(|b| entry(b, id));
            let merged = match (entry(ours, id), entry(theirs, id)) {
                (Some(a), Some(b)) if a == b || old == Some(b) => Some(a.clone()),
                (Some(a), Some(b)) if old == Some(a) => Some(b.clone()),
                (Some(a), Some(b)) => {
                    self.both.insert(id.to_string());
                    Some(merge_entry(old, a, b, &mut self.notes))
                }
                // Deleted on one side: kept, as the resolved sources may still have it.
                // Otherwise `update --prune` drops it right after.
                (one, other) => one.or(other).cloned(),
            };
            subsystems.extend(merged);
        }
        self.index.subsystems = subsystems;
        let (current, incoming) = (&ours.description, &theirs.description);
        self.index.description = three_way(base.map(|b| &b.description), current, incoming)
            .unwrap_or_else(|| {
                let (kept, side, dropped) = if current.is_empty() {
                    (incoming, "the incoming one", current)
                } else {
                    (current, "the current branch's", incoming)
                };
                if !dropped.is_empty() {
                    self.notes.push(format!(
                        "both branches changed the description of the project; kept {side}, dropped: {dropped}"
                    ));
                }
                kept
            })
            .clone();
        // The newer stamp decides whether this binary may write the base at all.
        let version = |i: &L0Index| i.generator.as_ref().map(|g| g.version.clone());
        if let Some(newer) = version(theirs) {
            if version(ours).is_none_or(|current| version_newer(&newer, &current)) {
                self.index.generator = theirs.generator.clone();
            }
        }
    }

    /// Writes the merged index and settles the conflicted cards, given a detection of the
    /// resolved sources. Returns what the user should know, one line each.
    ///
    /// Header fields written by hand are merged one by one into a card rendered from the
    /// merged entry; a generated card is removed (`update` renders it anew). A card edited by
    /// hand in a single branch keeps that text; one written by a person in both is left with
    /// its markers, as is every card when the versions of the index are unknown.
    pub fn resolve(mut self, analysis: &ProjectAnalysis) -> Result<Vec<String>> {
        // An entry changed on both sides describes the union of the two file sets. Recorded
        // as such, the merge itself does not count as a change of the subsystem.
        let detected = build_deterministic(analysis);
        for sub in &mut self.index.subsystems {
            if !self.both.contains(&sub.id) {
                continue;
            }
            if let Some(fresh) = detected.iter().find(|d| d.id == sub.id) {
                sub.files = fresh.files.clone();
            }
        }

        let git = GitCtx::new(&analysis.root_dir);
        // As `update` will read it back: the written entry and the commands of its index.
        let written = ProjectAnalysis {
            commands: self.index.commands.clone(),
            ..analysis.clone()
        };
        let render = |entry: &SubsystemInfo, header: &Overrides| {
            render_card_for(&header.apply(entry), &written, "update", &git)
        };
        let mut files: Vec<(PathBuf, String)> = Vec::new();
        let mut removals: Vec<PathBuf> = Vec::new();
        for id in &self.cards {
            let rel = card_rel(id);
            let path = self.knowledge_dir.join(&rel);
            let unknown = format!(
                "{rel}: cannot tell a hand edit from generated text; resolve its conflict markers, or delete the card and rerun the update to render it anew"
            );
            let Some(sides) = &self.sides else {
                self.notes.push(unknown);
                continue;
            };
            let card = self
                .source
                .as_ref()
                .and_then(|s| s.card_sides(&rel))
                .or_else(|| fs::read_to_string(&path).ok().map(|t| split_markers(&t)))
                .unwrap_or_default();
            let version = |text, index| Version::of(text, &rel, index, analysis);
            let base = card
                .base
                .map(|text| version(Some(text), sides.base.as_ref()));
            let ours = version(card.ours, Some(&sides.ours));
            let theirs = version(card.theirs, Some(&sides.theirs));
            let mut dropped = Vec::new();
            match settle(&rel, base.as_ref(), &ours, &theirs, &mut dropped) {
                Verdict::Keep(text) => files.push((path, text)),
                Verdict::Render(header) if header == Overrides::default() => removals.push(path),
                Verdict::Render(header) => {
                    match self.index.subsystems.iter().find(|s| s.l1_path == rel) {
                        Some(entry) => {
                            files.push((path, render(entry, &header)));
                            self.notes.append(&mut dropped);
                        }
                        None => self.notes.push(unknown),
                    }
                }
                Verdict::Leave => self.notes.push(format!(
                    "{rel} was edited by hand in both branches: resolve its conflict markers yourself"
                )),
            }
        }

        // Git deletes the card of an entry one branch deleted without a conflict. When the
        // sources are still there, what a person wrote in it comes back.
        if let (true, Some(source), Some(sides)) = (self.index_marked, &self.source, &self.sides) {
            for entry in &self.index.subsystems {
                let has = |index: &L0Index| index.subsystems.iter().any(|s| s.id == entry.id);
                let ours_survives = match (has(&sides.ours), has(&sides.theirs)) {
                    (true, false) => true,
                    (false, true) => false,
                    _ => continue,
                };
                let rel = card_rel(&entry.id);
                let path = self.knowledge_dir.join(&rel);
                if path.exists() || !detected.iter().any(|d| d.id == entry.id) {
                    continue;
                }
                let Some(card) = source.sides(&rel) else {
                    continue;
                };
                let (text, index) = if ours_survives {
                    (card.ours, &sides.ours)
                } else {
                    (card.theirs, &sides.theirs)
                };
                let version = Version::of(text, &rel, Some(index), analysis);
                match version.header {
                    None => files.push((path, version.text)),
                    Some(header) if header != Overrides::default() => {
                        files.push((path, render(entry, &header)))
                    }
                    Some(_) => {}
                }
            }
        }

        if self.index_marked {
            files.push((
                self.knowledge_dir.join("L0_index.json"),
                self.index.to_json_pretty()?,
            ));
        }
        commit_files(&files)?;
        for path in removals {
            // The index is already merged, so a second run would not report the notes again.
            fs::remove_file(&path).with_context(|| {
                let mut message = format!("Failed to remove {path:?}");
                for note in &self.notes {
                    message.push('\n');
                    message.push_str(note);
                }
                message
            })?;
        }
        Ok(self.notes)
    }
}

/// The value both sides agree on, or the one only one side changed since the known ancestor
/// `base`; `None` when they conflict.
fn three_way<T: PartialEq>(base: Option<T>, ours: T, theirs: T) -> Option<T> {
    if ours == theirs || base.as_ref() == Some(&theirs) {
        Some(ours)
    } else if base.as_ref() == Some(&ours) {
        Some(theirs)
    } else {
        None
    }
}

/// A summary with its provenance.
#[derive(Clone, Copy, PartialEq)]
struct Summary<'a> {
    text: &'a str,
    source: SummarySource,
    model: Option<&'a str>,
}

impl<'a> Summary<'a> {
    fn of(sub: &'a SubsystemInfo) -> Self {
        let hand_edited = sub.summary_source == SummarySource::Heuristic
            && !GENERATED_SUMMARY_PREFIXES
                .iter()
                .any(|p| sub.summary.starts_with(p));
        Self {
            text: &sub.summary,
            source: if hand_edited {
                SummarySource::Manual
            } else {
                sub.summary_source
            },
            model: sub.summary_model.as_deref(),
        }
    }
}

/// Merges an entry both sides changed: name, summary with its provenance and tags field by
/// field against the ancestor `old`; the technical fields follow the sources anyway. Every
/// written text that is dropped goes to `notes`.
fn merge_entry(
    old: Option<&SubsystemInfo>,
    a: &SubsystemInfo,
    b: &SubsystemInfo,
    notes: &mut Vec<String>,
) -> SubsystemInfo {
    let (ours, theirs) = (Summary::of(a), Summary::of(b));
    let merged_summary = if ours.text == theirs.text && ours.source != theirs.source {
        None
    } else {
        three_way(old.map(Summary::of), ours, theirs)
    };
    // In a conflict the higher source wins, a tie goes to the current branch.
    let summary = merged_summary.unwrap_or(if theirs.source > ours.source {
        theirs
    } else {
        ours
    });
    let incoming_won = summary != ours;
    let kept = |incoming: bool| {
        if incoming {
            "the incoming one"
        } else {
            "the current branch's"
        }
    };
    let id = &a.id;
    if merged_summary.is_none() {
        let dropped = if incoming_won { ours } else { theirs };
        if dropped.text != summary.text && dropped.source != SummarySource::Heuristic {
            notes.push(format!(
                "both branches changed the summary of `{id}`; kept {}, dropped ({}): {}",
                kept(incoming_won),
                format!("{:?}", dropped.source).to_lowercase(),
                dropped.text
            ));
        }
    }

    let name = three_way(old.map(|o| &o.name), &a.name, &b.name).unwrap_or_else(|| {
        let (name, dropped, source) = if incoming_won {
            (&b.name, &a.name, ours.source)
        } else {
            (&a.name, &b.name, theirs.source)
        };
        if source != SummarySource::Heuristic {
            notes.push(format!(
                "both branches changed the name of `{id}`; kept {}, dropped: {dropped}",
                kept(incoming_won)
            ));
        }
        name
    });

    // A set merge: what either side removed since the ancestor goes, the rest stays.
    let removed = |tag: &String, side: &SubsystemInfo| {
        old.is_some_and(|o| o.tags.contains(tag)) && !side.tags.contains(tag)
    };
    let mut tags: Vec<String> = a.tags.iter().filter(|t| !removed(t, b)).cloned().collect();
    for tag in &b.tags {
        if !a.tags.contains(tag) && !removed(tag, a) {
            tags.push(tag.clone());
        }
    }

    let mut merged = a.clone();
    merged.name = name.clone();
    merged.summary = summary.text.to_string();
    merged.summary_source = summary.source;
    merged.summary_model = summary.model.map(str::to_string);
    merged.tags = tags;
    merged.needs_review =
        summary.source != SummarySource::Heuristic && (a.needs_review || b.needs_review);
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_is_settled_by_who_wrote_its_versions() {
        let generated = |text: &str, summary: Option<&str>| Version {
            text: text.into(),
            header: Some(Overrides {
                summary: summary.map(str::to_string),
                ..Default::default()
            }),
        };
        let edited = |text: &str| Version {
            text: text.into(),
            header: None,
        };
        let render = |summary: Option<&str>| {
            Verdict::Render(Overrides {
                summary: summary.map(str::to_string),
                ..Default::default()
            })
        };
        let keep = |text: &str| Verdict::Keep(text.into());
        let plain = || generated("g", None);
        // (case, ancestor, current, incoming, verdict, notes)
        let table = [
            (
                "both generated",
                Some(plain()),
                plain(),
                plain(),
                render(None),
                0,
            ),
            (
                "a header taken back",
                Some(generated("b", Some("x"))),
                generated("a", Some("x")),
                plain(),
                render(None),
                0,
            ),
            (
                "a header beats none without an ancestor",
                None,
                plain(),
                generated("b", Some("x")),
                render(Some("x")),
                0,
            ),
            (
                "two headers",
                Some(plain()),
                generated("a", Some("x")),
                generated("b", Some("y")),
                render(Some("x")),
                1,
            ),
            (
                "edited against generated",
                Some(plain()),
                edited("e"),
                plain(),
                keep("e"),
                0,
            ),
            (
                "edited against the header of the ancestor",
                Some(generated("b", Some("x"))),
                generated("a", Some("x")),
                edited("e"),
                keep("e"),
                0,
            ),
            (
                "edited against a new header",
                Some(plain()),
                edited("e"),
                generated("b", Some("x")),
                Verdict::Leave,
                0,
            ),
            ("equal edits", None, edited("e"), edited("e"), keep("e"), 0),
            (
                "one edit is the ancestor's",
                Some(edited("e")),
                edited("e"),
                edited("f"),
                keep("f"),
                0,
            ),
            (
                "two edits",
                Some(plain()),
                edited("e"),
                edited("f"),
                Verdict::Leave,
                0,
            ),
        ];
        for (case, base, ours, theirs, verdict, count) in table {
            let mut notes = Vec::new();
            let got = settle("card.md", base.as_ref(), &ours, &theirs, &mut notes);
            assert_eq!(got, verdict, "{case}");
            assert_eq!(notes.len(), count, "{case}: {notes:?}");
        }
    }

    #[test]
    fn markers_split_into_both_versions() {
        for middle in ["", "||||||| base\nold\n"] {
            let text = format!("a\n<<<<<<< HEAD\nours\n{middle}=======\ntheirs\n>>>>>>> b\nz\n");
            let sides = split_markers(&text);
            assert_eq!(sides.ours.as_deref(), Some("a\nours\nz\n"));
            assert_eq!(sides.theirs.as_deref(), Some("a\ntheirs\nz\n"));
        }
    }

    fn merge(
        old: Option<&SubsystemInfo>,
        a: &SubsystemInfo,
        b: &SubsystemInfo,
    ) -> (SubsystemInfo, Vec<String>) {
        let mut notes = Vec::new();
        let merged = merge_entry(old, a, b, &mut notes);
        (merged, notes)
    }

    fn entry(summary: &str, source: SummarySource, tags: &[&str]) -> SubsystemInfo {
        SubsystemInfo {
            id: "core".into(),
            name: "Core".into(),
            summary: summary.into(),
            summary_source: source,
            tags: tags.iter().map(|t| t.to_string()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn an_entry_is_merged_field_by_field() {
        use SummarySource::{Agent, Heuristic, Llm, Manual};
        const GENERATED: &str = "Подсистема `core`";
        let old = entry("Old.", Llm, &["a", "b"]);
        // (case, ancestor, current, incoming, summary, source, tags, dropped texts)
        #[allow(clippy::type_complexity)]
        let table: &[(
            &str,
            bool,
            SubsystemInfo,
            SubsystemInfo,
            &str,
            _,
            &[&str],
            &[&str],
        )] = &[
            (
                "tag added, summary changed on the other side",
                true,
                entry("Old.", Llm, &["a", "b", "c"]),
                entry("New.", Manual, &["a", "b"]),
                "New.",
                Manual,
                &["a", "b", "c"],
                &[],
            ),
            (
                "tag removed, summary changed on the other side",
                true,
                entry("New.", Manual, &["a", "b"]),
                entry("Old.", Llm, &["b", "d"]),
                "New.",
                Manual,
                &["b", "d"],
                &[],
            ),
            (
                "equal text, different source",
                true,
                entry("Same.", Llm, &[]),
                entry("Same.", Agent, &[]),
                "Same.",
                Agent,
                &[],
                &[],
            ),
            (
                "agent against manual",
                true,
                entry("By an agent.", Agent, &[]),
                entry("By hand.", Manual, &[]),
                "By hand.",
                Manual,
                &[],
                &["(agent): By an agent."],
            ),
            (
                "llm against heuristic",
                true,
                entry(GENERATED, Heuristic, &[]),
                entry("By a model.", Llm, &[]),
                "By a model.",
                Llm,
                &[],
                &[],
            ),
            (
                "tie: the current branch wins",
                true,
                entry("Ours.", Manual, &[]),
                entry("Theirs.", Manual, &[]),
                "Ours.",
                Manual,
                &[],
                &["(manual): Theirs."],
            ),
            (
                "a heuristic text edited by hand counts as manual",
                true,
                entry("By a model.", Llm, &[]),
                entry("Typed over.", Heuristic, &[]),
                "Typed over.",
                Manual,
                &[],
                &["(llm): By a model."],
            ),
            (
                "unknown ancestor",
                false,
                entry("Ours.", Llm, &["a"]),
                entry("Theirs.", Agent, &["b"]),
                "Theirs.",
                Agent,
                &["a", "b"],
                &["(llm): Ours."],
            ),
        ];
        for (case, known, a, b, summary, source, tags, dropped) in table {
            let (merged, notes) = merge(known.then_some(&old), a, b);
            assert_eq!(merged.summary, *summary, "{case}");
            assert_eq!(merged.summary_source, *source, "{case}");
            assert_eq!(merged.tags, *tags, "{case}");
            assert_eq!(notes.len(), dropped.len(), "{case}: {notes:?}");
            for (note, text) in notes.iter().zip(*dropped) {
                assert!(note.ends_with(text), "{case}: {note}");
            }
        }
    }

    #[test]
    fn a_review_flag_of_either_side_survives_unless_the_summary_is_generated() {
        let flagged = |source, summary| SubsystemInfo {
            needs_review: true,
            ..entry(summary, source, &[])
        };
        let ours = entry("By hand.", SummarySource::Manual, &[]);
        let (merged, _) = merge(None, &ours, &flagged(SummarySource::Llm, "By a model."));
        assert!(merged.needs_review);
        let generated = "Подсистема `core`";
        let ours = flagged(SummarySource::Heuristic, generated);
        let theirs = entry(generated, SummarySource::Heuristic, &["a"]);
        assert!(!merge(None, &ours, &theirs).0.needs_review);
    }

    #[test]
    fn a_dropped_name_is_reported_with_the_side_that_won() {
        let named = |name: &str, summary: &str, source| SubsystemInfo {
            name: name.into(),
            ..entry(summary, source, &[])
        };
        let ours = named("Ours", "By a model.", SummarySource::Llm);
        let theirs = named("Theirs", "By hand.", SummarySource::Manual);
        let (merged, notes) = merge(None, &ours, &theirs);
        assert_eq!(merged.name, "Theirs");
        assert_eq!(
            notes,
            [
                "both branches changed the summary of `core`; kept the incoming one, dropped (llm): By a model.",
                "both branches changed the name of `core`; kept the incoming one, dropped: Ours",
            ]
        );
    }
}
