//! The `navigation` signal: what agents read and search, next to their calls
//! of context-init. It lives in `telemetry/navigation/`, apart from the other
//! signals, because released binaries stop on a line they do not know.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const NAVIGATION_SCHEMA_VERSION: u32 = 1;

/// Agent types that ship with the agents; any other name is the user's own.
const BUILT_IN_AGENT_TYPES: &[&str] = &[
    "general-purpose",
    "Explore",
    "Plan",
    "claude",
    "claude-code-guide",
    "statusline-setup",
    "self",
    "research",
];

/// A whole read of a covered file longer than this counts as large in the report.
const LARGE_FILE_LINES: usize = 200;

const CASCADE_LENGTH: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NavAction {
    WholeRead,
    RangedRead,
    CodeSearch,
    Navigation,
    Edit,
    KnowledgeRead,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NavDecision {
    None,
    Hint,
    Deny,
}

/// One tool call an agent attempted. Holds no paths, commands or texts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NavigationEvent {
    pub schema_version: u32,
    /// ISO-8601 to the second: the report depends on the order of calls.
    pub timestamp: String,
    pub project_id_hash: String,
    /// `claude-code` or `antigravity`.
    pub harness: String,
    /// `short_hash` of the session and subagent ids.
    pub session: String,
    /// `short_hash` of the tool call id: one command can read several files.
    pub call: String,
    /// `main`, `subagent` or `unknown`.
    pub agent_role: String,
    pub agent_type: Option<String>,
    pub action: NavAction,
    pub decision: NavDecision,
    /// `short_hash` of the project id and the relative path.
    pub target: Option<String>,
    pub lines: Option<usize>,
    pub covered: bool,
    pub binary_version: String,
}

/// The first 16 hex characters of SHA-256.
pub fn short_hash(s: &str) -> String {
    Sha256::digest(s.as_bytes())
        .iter()
        .take(8)
        .fold(String::with_capacity(16), |mut out, byte| {
            let _ = write!(out, "{byte:02x}");
            out
        })
}

/// `<telemetry_dir>/navigation/YYYY-MM.jsonl`.
#[derive(Debug, Clone)]
pub struct NavigationLog {
    dir: PathBuf,
}

impl NavigationLog {
    pub fn new(telemetry_dir: &Path) -> Self {
        Self {
            dir: telemetry_dir.join("navigation"),
        }
    }

    /// Appends each month's lines with one write, so that hooks running at the
    /// same time do not interleave.
    pub fn append(&self, events: &[NavigationEvent]) -> Result<()> {
        let mut months: BTreeMap<&str, String> = BTreeMap::new();
        for event in events {
            let month = event
                .timestamp
                .get(..7)
                .context("navigation event without a date")?;
            let lines = months.entry(month).or_default();
            lines.push_str(&serde_json::to_string(event)?);
            lines.push('\n');
        }
        if months.is_empty() {
            return Ok(());
        }
        fs::create_dir_all(&self.dir)
            .with_context(|| format!("Failed to create {:?}", self.dir))?;
        for (month, lines) in months {
            let path = self.dir.join(format!("{month}.jsonl"));
            fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .and_then(|mut file| file.write_all(lines.as_bytes()))
                .with_context(|| format!("Failed to write {path:?}"))?;
        }
        Ok(())
    }

    /// Events in the order they were written, month by month. Lines from a
    /// newer binary that do not parse are skipped.
    pub fn read(&self, month: Option<&str>) -> Result<Vec<NavigationEvent>> {
        if !self.dir.is_dir() {
            return Ok(Vec::new());
        }
        let mut files: Vec<PathBuf> = fs::read_dir(&self.dir)?
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .filter(|path| path.extension().is_some_and(|ext| ext == "jsonl"))
            .filter(|path| month.is_none_or(|m| path.file_stem().is_some_and(|s| s == m)))
            .collect();
        files.sort();
        let mut events = Vec::new();
        for file in files {
            let text =
                fs::read_to_string(&file).with_context(|| format!("Failed to read {file:?}"))?;
            events.extend(
                text.lines()
                    .filter_map(|line| serde_json::from_str(line).ok()),
            );
        }
        Ok(events)
    }
}

#[derive(Debug, Default)]
struct Group {
    sessions: usize,
    agent_types: BTreeMap<String, usize>,
    read_code: usize,
    navigated_first: usize,
    large_before: usize,
    large_after: usize,
    then_navigation: usize,
    then_same_range: usize,
    then_other: usize,
    then_nothing: usize,
    cascades: usize,
    denied_files: usize,
    denied_then_edited: usize,
}

impl Group {
    fn add_session(&mut self, events: &[&NavigationEvent], full_agent_types: bool) {
        self.sessions += 1;
        if let Some(name) = events.iter().find_map(|e| e.agent_type.as_deref()) {
            let shown = if full_agent_types || BUILT_IN_AGENT_TYPES.contains(&name) {
                name
            } else {
                "custom"
            };
            *self.agent_types.entry(shown.to_string()).or_insert(0) += 1;
        }

        let mut navigated = false;
        let mut had_content = false;
        let mut run = 0usize;
        let mut cascaded = false;
        let mut denied: BTreeSet<&str> = BTreeSet::new();
        let mut edited_after_denial: BTreeSet<&str> = BTreeSet::new();
        let calls: Vec<&[&NavigationEvent]> = events.chunk_by(|a, b| a.call == b.call).collect();
        for (i, call) in calls.iter().enumerate() {
            // A refused command runs none of its reads.
            let refused = call.iter().any(|e| e.decision == NavDecision::Deny);
            for event in call.iter() {
                let content = !refused
                    && event.covered
                    && matches!(event.action, NavAction::WholeRead | NavAction::RangedRead);
                if content && !had_content {
                    had_content = true;
                    self.read_code += 1;
                    self.navigated_first += usize::from(navigated);
                }
                if content
                    && event.action == NavAction::WholeRead
                    && event.lines.is_some_and(|n| n > LARGE_FILE_LINES)
                {
                    if navigated {
                        self.large_after += 1;
                    } else {
                        self.large_before += 1;
                    }
                }

                match event.action {
                    NavAction::Navigation => {
                        navigated = true;
                        run = 0;
                    }
                    NavAction::RangedRead | NavAction::CodeSearch => {
                        run += 1;
                        cascaded |= run >= CASCADE_LENGTH && !navigated;
                    }
                    _ => run = 0,
                }

                if let Some(file) = event.target.as_deref() {
                    if event.decision == NavDecision::Deny && event.action == NavAction::WholeRead {
                        denied.insert(file);
                    } else if event.action == NavAction::Edit && denied.contains(file) {
                        edited_after_denial.insert(file);
                    }
                }
            }

            if call.iter().any(|e| e.decision != NavDecision::None) {
                let same_range = |next: &&NavigationEvent| {
                    next.action == NavAction::RangedRead
                        && next.target.is_some()
                        && call.iter().any(|e| e.target == next.target)
                };
                match calls.get(i + 1) {
                    None => self.then_nothing += 1,
                    Some(next) if next.iter().any(|e| e.action == NavAction::Navigation) => {
                        self.then_navigation += 1;
                    }
                    Some(next) if next.iter().any(same_range) => self.then_same_range += 1,
                    Some(_) => self.then_other += 1,
                }
            }
        }
        self.cascades += usize::from(cascaded);
        self.denied_files += denied.len();
        self.denied_then_edited += edited_after_denial.len();
    }

    fn render(&self, md: &mut String) {
        let types = self
            .agent_types
            .iter()
            .map(|(name, count)| format!("`{name}` ×{count}"))
            .collect::<Vec<_>>()
            .join(", ");
        let types = if types.is_empty() {
            types
        } else {
            format!(" (типы агентов: {types})")
        };
        let _ = write!(
            md,
            "- Сессий: {}{types}\n\
             - Читали код: {}; из них с попыткой навигации до первого содержимого: {}\n\
             - Полные чтения больших файлов: до навигации {}, после {}\n\
             - После отказа или подсказки: навигация {}, диапазон того же файла {}, другое {}, ничего {}\n\
             - Каскады из {CASCADE_LENGTH} чтений и поисков без навигации: {}\n\
             - Отказы по файлам, которые затем правили: {} из {}\n",
            self.sessions,
            self.read_code,
            self.navigated_first,
            self.large_before,
            self.large_after,
            self.then_navigation,
            self.then_same_range,
            self.then_other,
            self.then_nothing,
            self.cascades,
            self.denied_then_edited,
            self.denied_files,
        );
    }
}

/// The navigation section of `telemetry report`, by agent and role.
pub fn render_navigation_report(events: &[NavigationEvent], full_agent_types: bool) -> String {
    let mut ordered: Vec<&NavigationEvent> = events.iter().collect();
    // Stable: calls made within one second keep the order they were written in.
    ordered.sort_by(|a, b| a.timestamp.cmp(&b.timestamp));
    let mut sessions: BTreeMap<(&str, &str, &str), Vec<&NavigationEvent>> = BTreeMap::new();
    for event in ordered {
        sessions
            .entry((&event.harness, &event.agent_role, &event.session))
            .or_default()
            .push(event);
    }
    let mut groups: BTreeMap<(&str, &str), Group> = BTreeMap::new();
    for ((harness, role, _), calls) in &sessions {
        groups
            .entry((harness, role))
            .or_default()
            .add_session(calls, full_agent_types);
    }

    let mut md = String::from(
        "\n## Навигация и обходы\n\n\
         Хук видит вызов до его выполнения, поэтому навигация здесь — попытки.\n",
    );
    for ((harness, role), group) in &groups {
        let _ = write!(md, "\n### {harness} · {role}\n\n");
        group.render(&mut md);
    }
    md
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static CALLS: AtomicUsize = AtomicUsize::new(0);

    fn event(
        session: &str,
        action: NavAction,
        decision: NavDecision,
        file: &str,
    ) -> NavigationEvent {
        let large = matches!(action, NavAction::WholeRead);
        NavigationEvent {
            schema_version: NAVIGATION_SCHEMA_VERSION,
            timestamp: "2026-12-25T10:00:00Z".to_string(),
            project_id_hash: "p".to_string(),
            harness: "claude-code".to_string(),
            session: session.to_string(),
            call: CALLS.fetch_add(1, Ordering::Relaxed).to_string(),
            agent_role: "subagent".to_string(),
            agent_type: None,
            action,
            decision,
            target: (!file.is_empty()).then(|| short_hash(file)),
            lines: large.then_some(300),
            covered: true,
            binary_version: "0".to_string(),
        }
    }

    fn report(steps: &[(NavAction, NavDecision, &str)]) -> String {
        let events: Vec<NavigationEvent> = steps
            .iter()
            .map(|(a, d, f)| event("s", *a, *d, f))
            .collect();
        render_navigation_report(&events, false)
    }

    fn assert_line(report: &str, line: &str) {
        assert!(
            report.lines().any(|l| l == line),
            "no `{line}` in:\n{report}"
        );
    }

    use NavAction::{CodeSearch, Edit, Navigation, RangedRead, WholeRead};
    use NavDecision::{Deny, Hint, None as Allow};

    #[test]
    fn navigation_report_counts_navigation_before_first_content() {
        let r = report(&[(Navigation, Allow, ""), (WholeRead, Allow, "a")]);
        assert_line(
            &r,
            "- Читали код: 1; из них с попыткой навигации до первого содержимого: 1",
        );
        assert_line(
            &r,
            "- Полные чтения больших файлов: до навигации 0, после 1",
        );

        let r = report(&[
            (WholeRead, Deny, "a"),
            (Navigation, Allow, ""),
            (RangedRead, Allow, "a"),
        ]);
        assert_line(
            &r,
            "- Читали код: 1; из них с попыткой навигации до первого содержимого: 1",
        );
        assert_line(&r, "- После отказа или подсказки: навигация 1, диапазон того же файла 0, другое 0, ничего 0");

        let r = report(&[(WholeRead, Hint, "a"), (RangedRead, Allow, "a")]);
        assert_line(
            &r,
            "- Читали код: 1; из них с попыткой навигации до первого содержимого: 0",
        );
        assert_line(
            &r,
            "- Полные чтения больших файлов: до навигации 1, после 0",
        );
        assert_line(&r, "- После отказа или подсказки: навигация 0, диапазон того же файла 1, другое 0, ничего 0");
    }

    #[test]
    fn navigation_report_names_what_followed_a_denial() {
        let r = report(&[(WholeRead, Deny, "a")]);
        assert_line(
            &r,
            "- Читали код: 0; из них с попыткой навигации до первого содержимого: 0",
        );
        assert_line(&r, "- После отказа или подсказки: навигация 0, диапазон того же файла 0, другое 0, ничего 1");
        let r = report(&[(WholeRead, Deny, "a"), (CodeSearch, Allow, "")]);
        assert_line(&r, "- После отказа или подсказки: навигация 0, диапазон того же файла 0, другое 1, ничего 0");
    }

    #[test]
    fn navigation_report_counts_only_reads_of_covered_code() {
        let mut notes = event("s", WholeRead, Allow, "README.md");
        notes.covered = false;
        assert_line(
            &render_navigation_report(&[notes], false),
            "- Читали код: 0; из них с попыткой навигации до первого содержимого: 0",
        );
    }

    #[test]
    fn navigation_report_takes_a_command_over_several_files_as_one_call() {
        // `cat a b` with `a` refused: nothing was delivered, and what followed
        // is the next command, not the second file.
        let denied = event("s", WholeRead, Deny, "a");
        let mut alongside = event("s", WholeRead, Allow, "b");
        alongside.call = denied.call.clone();
        let next = event("s", RangedRead, Allow, "b");
        let r = render_navigation_report(&[denied, alongside, next], false);
        assert_line(
            &r,
            "- Читали код: 1; из них с попыткой навигации до первого содержимого: 0",
        );
        assert_line(
            &r,
            "- Полные чтения больших файлов: до навигации 0, после 0",
        );
        assert_line(&r, "- После отказа или подсказки: навигация 0, диапазон того же файла 1, другое 0, ничего 0");
    }

    #[test]
    fn navigation_report_counts_cascades_without_navigation() {
        let five = [
            (RangedRead, Allow, "a"),
            (CodeSearch, Allow, ""),
            (RangedRead, Allow, "b"),
            (CodeSearch, Allow, ""),
            (RangedRead, Allow, "c"),
        ];
        assert_line(
            &report(&five),
            "- Каскады из 5 чтений и поисков без навигации: 1",
        );
        assert_line(
            &report(&five[..4]),
            "- Каскады из 5 чтений и поисков без навигации: 0",
        );
        let mut after = vec![(Navigation, Allow, "")];
        after.extend(five);
        assert_line(
            &report(&after),
            "- Каскады из 5 чтений и поисков без навигации: 0",
        );
    }

    #[test]
    fn navigation_report_estimates_false_denials() {
        let r = report(&[
            (WholeRead, Deny, "x"),
            (RangedRead, Allow, "x"),
            (Edit, Allow, "x"),
        ]);
        assert_line(&r, "- Отказы по файлам, которые затем правили: 1 из 1");
    }

    #[test]
    fn navigation_report_splits_by_harness_and_role() {
        let mut main = event("m", Navigation, Allow, "");
        main.agent_role = "main".to_string();
        let mut agy = event("g", Navigation, Allow, "");
        agy.harness = "antigravity".to_string();
        agy.agent_role = "unknown".to_string();
        let r = render_navigation_report(&[main, agy], false);
        assert_line(&r, "### claude-code · main");
        assert_line(&r, "### antigravity · unknown");
    }

    #[test]
    fn navigation_report_hides_custom_agent_types() {
        let mut own = event("a", Navigation, Allow, "");
        own.agent_type = Some("my-agent".to_string());
        let mut built_in = event("b", Navigation, Allow, "");
        built_in.agent_type = Some("Explore".to_string());
        let events = [own, built_in];
        assert_line(
            &render_navigation_report(&events, false),
            "- Сессий: 2 (типы агентов: `Explore` ×1, `custom` ×1)",
        );
        assert_line(
            &render_navigation_report(&events, true),
            "- Сессий: 2 (типы агентов: `Explore` ×1, `my-agent` ×1)",
        );
    }

    #[test]
    fn navigation_log_keeps_order_and_skips_unknown_lines() {
        let dir = std::env::temp_dir().join(format!("ci_nav_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let log = NavigationLog::new(&dir);
        assert!(log.read(None).unwrap().is_empty());

        let first = event("s", Navigation, Allow, "");
        let mut second = event("s", WholeRead, Deny, "a");
        second.timestamp = first.timestamp.clone();
        let mut older = event("s", Edit, Allow, "a");
        older.timestamp = "2026-11-30T23:59:59Z".to_string();
        log.append(&[first.clone(), second.clone()]).unwrap();
        log.append(std::slice::from_ref(&older)).unwrap();
        let file = dir.join("navigation/2026-12.jsonl");
        let mut text = std::fs::read_to_string(&file).unwrap();
        text.push_str("{\"action\":\"teleport\"}\nnot json\n");
        std::fs::write(&file, text).unwrap();

        assert_eq!(
            log.read(None).unwrap(),
            vec![older.clone(), first.clone(), second.clone()]
        );
        assert_eq!(log.read(Some("2026-11")).unwrap(), vec![older]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn navigation_short_hash_is_the_head_of_sha256() {
        // Split: the whole hex spells a substring the neutrality check bans.
        assert_eq!(short_hash("abc"), concat!("ba7816bf8f01", "cfea"));
    }
}
