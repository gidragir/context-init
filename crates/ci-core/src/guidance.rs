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
    let outline = outline_command(rtk, "<subsystem_id>", root, None);
    let search_tail = root.map_or_else(String::new, |r| format!(" {}", shell_quote(r)));
    format!(
        "This project has a context-init knowledge base of its subsystems.\nFind the subsystem for a symbol or topic: {search}{search_tail}\nOutline a file with line numbers, then read only the range you need: {outline} --files <file>"
    )
}

/// The block `setup` writes into the rules file of an agent without a plugin.
pub fn render_rule(rtk: bool) -> String {
    let mcp: String = COMMANDS
        .iter()
        .filter_map(|doc| Some((doc.mcp?, doc.purpose_en)))
        .map(|(call, purpose)| format!("- `{call}` — {purpose}.\n"))
        .collect();
    let cli: String = [
        "search",
        "pack-toc",
        "pack-files",
        "pack-compress",
        "graph",
        "check",
    ]
    .into_iter()
    .map(|name| {
        format!(
            "- `{}` — {}.\n",
            cli_line(name, rtk),
            command(name).purpose_en
        )
    })
    .collect();
    format!(
        "## context-init knowledge base\n\n\
This project is indexed by context-init (L0-L2). Use it before reading source files broadly.\n\
Always pass `\"path\": \"<repo_root>\"`.\n\n\
### Main session (MCP)\n\n\
{mcp}\n\
Reply ends with `truncated: true`? Repeat with `\"cursor\":\"<next_cursor>\"` or narrow `files`. On drift run `context_update`.\n\n\
### Subagents and scripts (CLI)\n\n\
{cli}\
For a known string, `rg` is faster.\n"
    )
}

/// The usage protocol the MCP server advertises.
pub fn server_instructions() -> String {
    let call = |name: &str| command(name).mcp.unwrap_or_default();
    format!(
        "context-init: navigate the project via its L0-L2 knowledge base instead of reading files broadly. \
Always pass \"path\": \"<repo_root>\". \
Route: {} -> {} -> {}. \
To find a symbol: {}. Compressed code: {}. style=\"compact\" (default) is the densest. \
If a reply ends with truncated: true, repeat the same call with \"cursor\": \"<next_cursor>\" or narrow it with files=[...]. \
Before finishing run {}; on drift run context_update.",
        call("subsystems"),
        call("pack-toc"),
        call("pack-files"),
        call("search"),
        call("pack-compress"),
        call("check"),
    )
}

/// The protocol part of the generated `AGENTS.md` section. The file is
/// committed, so nothing in it may depend on the machine that wrote it.
pub fn agents_section(map_pointer: &str) -> String {
    let pack = command("pack-compress").cli;
    let check = command("check").cli;
    let graph = command("graph").cli;
    format!(
        "### ⚡ MCP-First Protocol (context-init)\n\n\
Во все вызовы передавайте `\"path\": \"<repo_root>\"`.\n\n\
1. `context_get_subsystems` — карта подсистем проекта (L0).\n\
2. `context_get_subsystem(subsystem_id)` — компактная L1-карточка подсистемы.\n\
3. `context_pack(subsystem_id, mode=\"toc\")` — символы со строками; `context_pack(subsystem_id, compress=true)` — AST-сжатый код (`style=\"compact\"` по умолчанию).\n\
4. `context_pack(subsystem_id, files=[\"<file>\"], compress=false)` — точный код нужных файлов.\n\
5. `context_check` — проверка архитектурного дрейфа перед сдачей задачи.\n\n\
Ответ с `truncated: true` — повторите вызов с `cursor` из футера или сузьте `files`.\n\n\
Без доступа к MCP (субагенты, скрипты): `{pack}` (`--toc`, `--files <f> --no-compress`, `--cursor \"cur_...\"`) и `{check}`. Кто вызывает функцию Rust и что затронет её правка: `{graph}` (`--mode impact`), а не `rg`.\n\n\
### 📦 Подсистемы\n\n\
Перечень подсистем здесь не дублируется: {map_pointer}.\n"
    )
}

/// The command that outlines a subsystem, ready to paste into a shell. `--files`
/// splits on commas, so a file with one in its name is left out.
pub fn outline_command(rtk: bool, id: &str, root: Option<&str>, file: Option<&str>) -> String {
    let mut command = cli_line("pack-toc", rtk).replace("<subsystem_id>", id);
    if let Some(root) = root {
        command = command.replace(" --toc", &format!(" {} --toc", shell_quote(root)));
    }
    if let Some(file) = file.filter(|f| !f.contains(',')) {
        // `=` keeps a name that starts with `-` from reading as an option.
        let flag = if file.starts_with('-') {
            "--files="
        } else {
            "--files "
        };
        command = format!("{command} {flag}{}", shell_quote(file));
    }
    command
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
    fn outline_command_keeps_a_dashed_name_a_value() {
        assert!(outline_command(false, "root", None, Some("-x.rs")).ends_with("--files=-x.rs"));
    }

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

    #[test]
    fn rule_block_is_short_and_lists_the_commands() {
        for rtk in [false, true] {
            let rule = render_rule(rtk);
            assert!(
                rule.lines().count() <= 25,
                "{}:\n{rule}",
                rule.lines().count()
            );
            for name in ["search", "pack-toc", "pack-files", "graph"] {
                assert!(rule.contains(&cli_line(name, rtk)), "{name}:\n{rule}");
            }
            for doc in COMMANDS {
                assert!(rule.contains(doc.mcp.unwrap_or(doc.cli)), "{}", doc.name);
            }
            assert_eq!(rule.contains("rtk "), rtk, "{rule}");
            assert!(rule.contains("Subagents and scripts"), "{rule}");
        }
    }

    #[test]
    fn server_instructions_carry_every_mcp_call() {
        let text = server_instructions();
        for call in COMMANDS.iter().filter_map(|doc| doc.mcp) {
            assert!(text.contains(call), "missing {call}: {text}");
        }
        assert!(!text.contains("rtk"), "{text}");
        assert!(text.len() <= 4096, "{}", text.len());
        assert!(text.contains("cursor") && text.contains("context_update"));
    }

    #[test]
    fn agents_md_protocol_never_names_a_host_tool() {
        let text = agents_section("`context_get_subsystems` (MCP)");
        assert!(!text.contains("rtk"), "{text}");
        assert!(text.starts_with("### ⚡ MCP-First Protocol (context-init)\n"));
        assert!(
            text.ends_with("`context_get_subsystems` (MCP).\n"),
            "{text}"
        );
        for name in ["pack-compress", "check", "graph"] {
            assert!(text.contains(command(name).cli), "{name}: {text}");
        }
    }
}
