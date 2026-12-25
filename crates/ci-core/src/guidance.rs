//! The single table of agent-facing commands and the texts built from it.

/// One command an agent is pointed at, in its CLI and MCP forms.
pub struct CommandDoc {
    pub name: &'static str,
    /// Without the `rtk` prefix: that belongs to a host, not to the command.
    pub cli: &'static str,
    pub mcp: Option<&'static str>,
    pub purpose_en: &'static str,
    pub purpose_ru: &'static str,
}

pub const COMMANDS: &[CommandDoc] = &[
    CommandDoc {
        name: "search",
        cli: "context-init search \"<query>\"",
        mcp: Some("context_search {\"path\":\"<repo_root>\",\"query\":\"<query>\"}"),
        purpose_en: "Find the subsystem for a symbol or topic",
        purpose_ru: "Найти подсистему по символу или теме",
    },
    CommandDoc {
        name: "subsystems",
        cli: "context-init subsystems",
        mcp: Some("context_get_subsystems {\"path\":\"<repo_root>\"}"),
        purpose_en: "List the subsystems of the project",
        purpose_ru: "Список подсистем проекта",
    },
    CommandDoc {
        name: "pack-toc",
        cli: "context-init pack <subsystem_id> --toc",
        mcp: Some(
            "context_pack {\"path\":\"<repo_root>\",\"subsystem_id\":\"<id>\",\"mode\":\"toc\"}",
        ),
        purpose_en: "Outline of a subsystem with line numbers",
        purpose_ru: "Оглавление подсистемы со строками",
    },
    CommandDoc {
        name: "pack-files",
        cli: "context-init pack <subsystem_id> --files <file> --no-compress",
        mcp: Some(
            "context_pack {\"path\":\"<repo_root>\",\"subsystem_id\":\"<id>\",\"files\":[\"<file>\"],\"compress\":false}",
        ),
        purpose_en: "Exact code of the named files",
        purpose_ru: "Точный код названных файлов",
    },
    CommandDoc {
        name: "pack-compress",
        cli: "context-init pack <subsystem_id> --compress --max-lines 200",
        mcp: Some(
            "context_pack {\"path\":\"<repo_root>\",\"subsystem_id\":\"<id>\",\"compress\":true}",
        ),
        purpose_en: "Compressed code of a subsystem",
        purpose_ru: "Сжатый код подсистемы",
    },
    CommandDoc {
        name: "graph",
        cli: "context-init graph <name>",
        mcp: None,
        purpose_en: "Callers of a Rust function and what a change can reach",
        purpose_ru: "Кто вызывает функцию Rust и что затронет её правка",
    },
    CommandDoc {
        name: "check",
        cli: "context-init check --compact",
        mcp: Some("context_check {\"path\":\"<repo_root>\"}"),
        purpose_en: "Check the knowledge base for drift",
        purpose_ru: "Проверить расхождение базы знаний",
    },
];

/// The entry named `name`. Names are compile-time constants of this crate and
/// its callers, so an unknown one is a bug.
pub fn command(name: &str) -> &'static CommandDoc {
    COMMANDS
        .iter()
        .find(|doc| doc.name == name)
        .unwrap_or_else(|| panic!("unknown command `{name}`"))
}

pub fn cli_line(name: &str, rtk: bool) -> String {
    let prefix = if rtk { "rtk " } else { "" };
    format!("{prefix}{}", command(name).cli)
}

pub fn knowledge_deny_text(rtk: bool) -> String {
    format!(
        "Direct read of .context-init/knowledge/ is forbidden. Use MCP tools (context_get_subsystems, context_get_subsystem, context_pack, context_search) or CLI: {} and {}.",
        cli_line("search", rtk),
        cli_line("pack-toc", rtk)
    )
}

pub fn large_file_text(lines: usize, subsystem_id: &str, command: &str) -> String {
    format!(
        "{lines} lines, subsystem {subsystem_id}. Outline with line numbers: {command}. Then read the range you need."
    )
}

/// `root` is given when the agent is not in the project root: the CLI does not
/// look upwards, so the commands then have to name it.
pub fn subagent_start_text(rtk: bool, root: Option<&str>) -> String {
    let search = cli_line("search", rtk);
    let mut outline = cli_line("pack-toc", rtk);
    let mut search_tail = String::new();
    if let Some(root) = root {
        let root = shell_quote(root);
        outline = outline.replace(" --toc", &format!(" {root} --toc"));
        search_tail = format!(" {root}");
    }
    format!(
        "This project has a context-init knowledge base of its subsystems.\nFind the subsystem for a symbol or topic: {search}{search_tail}\nOutline a file with line numbers, then read only the range you need: {outline} --files <file>"
    )
}

/// A word a POSIX shell reads back as `text`.
fn shell_quote(text: &str) -> String {
    let plain = !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_alphanumeric() || "_-./".contains(c));
    if plain {
        text.to_string()
    } else {
        format!("'{}'", text.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn large_file_text_names_size_subsystem_and_command() {
        assert_eq!(
            large_file_text(
                755,
                "src_cli_hook",
                "context-init pack src_cli_hook --toc --files src/cli/hook.rs"
            ),
            "755 lines, subsystem src_cli_hook. Outline with line numbers: context-init pack src_cli_hook --toc --files src/cli/hook.rs. Then read the range you need."
        );
    }

    #[test]
    fn cli_line_adds_the_rtk_prefix_on_request() {
        assert_eq!(
            cli_line("pack-toc", true),
            "rtk context-init pack <subsystem_id> --toc"
        );
        assert_eq!(
            cli_line("pack-toc", false),
            "context-init pack <subsystem_id> --toc"
        );
    }

    #[test]
    fn command_table_has_unique_names_and_no_host_prefix() {
        let mut names = HashSet::new();
        for doc in COMMANDS {
            assert!(names.insert(doc.name), "duplicate {}", doc.name);
            assert!(!doc.cli.contains("rtk"), "{}", doc.cli);
            assert!(!doc.mcp.unwrap_or("").contains("rtk"), "{}", doc.name);
        }
        let expected = [
            "search",
            "subsystems",
            "pack-toc",
            "pack-files",
            "pack-compress",
            "graph",
            "check",
        ];
        assert_eq!(names, expected.into_iter().collect::<HashSet<_>>());
    }

    #[test]
    fn knowledge_deny_text_offers_search_and_outline() {
        let plain = knowledge_deny_text(false);
        assert!(!plain.contains("rtk"));
        assert!(plain.contains(".context-init/knowledge/"));
        assert!(plain.contains(&cli_line("search", false)));
        assert!(plain.contains(&cli_line("pack-toc", false)));
        assert!(knowledge_deny_text(true).contains(&cli_line("search", true)));
    }

    #[test]
    fn subagent_start_text_is_three_lines() {
        let text = subagent_start_text(false, None);
        assert_eq!(text.lines().count(), 3);
        assert!(text.contains(&cli_line("search", false)));
        assert!(text.contains(&cli_line("pack-toc", false)));
        assert!(!text.contains("rtk"));
        assert!(subagent_start_text(true, None).contains("rtk context-init search"));
    }
}
