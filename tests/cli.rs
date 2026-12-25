//! End-to-end tests of the `context-init` binary with an isolated HOME/XDG environment.

mod support;

#[path = "../crates/ci-core/src/analysis/detector/tests/metadata_fixture.rs"]
mod metadata_fixture;

use ci_mcp::{ContextInitServer, McpTaskParams};
use rmcp::handler::server::wrapper::Parameters;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use support::{central_indexes, stderr, stdout, Sandbox};

#[test]
fn cli_version_matches_cargo() {
    let sb = Sandbox::new("version");
    let out = sb.run(&["--version"]);
    assert!(out.status.success());
    assert!(stdout(&out).contains(env!("CARGO_PKG_VERSION")));
}

#[test]
fn cli_init_writes_repo_storage_by_default() {
    let sb = Sandbox::new("init");
    sb.write_fixture();
    let out = sb.run(&["init", ".", "--compact"]);
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    assert!(sb
        .project()
        .join(".context-init/knowledge/L0_index.json")
        .is_file());
    assert!(central_indexes(&sb.data_home()).is_empty());
    assert!(!sb.project().join(".agents").exists());

    let full = sb.run(&["init", ".", "--force"]);
    assert!(full.status.success(), "{}{}", stdout(&full), stderr(&full));
    let all = format!("{}{}", stdout(&full), stderr(&full));
    assert!(all.contains("linguist-generated"), "{all}");
}

#[test]
fn cli_init_central_mode_writes_central() {
    let sb = Sandbox::new("init_central");
    sb.write_fixture();
    fs::write(
        sb.project().join(".context-init.toml"),
        "storage = \"central\"\n",
    )
    .unwrap();
    let out = sb.run(&["init", ".", "--compact"]);
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    assert_eq!(central_indexes(&sb.data_home()).len(), 1);
    assert!(!sb.project().join(".context-init/knowledge").exists());
}

#[test]
fn cli_check_hints_storage_mismatch() {
    let sb = Sandbox::new("mismatch");
    sb.write_fixture();
    let toml = sb.project().join(".context-init.toml");
    fs::write(&toml, "storage = \"central\"\n").unwrap();
    assert!(sb.run(&["init", ".", "--compact"]).status.success());
    fs::remove_file(&toml).unwrap();
    let out = sb.run(&["check", "."]);
    let all = format!("{}{}", stdout(&out), stderr(&out));
    assert!(all.contains("migrate --to central"), "{all}");
}

fn copy_dir(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap().flatten() {
        let to = dst.join(entry.file_name());
        if entry.path().is_dir() {
            copy_dir(&entry.path(), &to);
        } else {
            fs::copy(entry.path(), &to).unwrap();
        }
    }
}

#[test]
fn cli_clone_at_other_path_works_without_init() {
    let sb = Sandbox::new("clone");
    sb.write_fixture();
    assert!(sb.run(&["init", ".", "--compact"]).status.success());
    let index = ci_core::storage::L0Index::load_from_file(
        &sb.project().join(".context-init/knowledge/L0_index.json"),
    )
    .unwrap();
    let id = index.subsystems[0].id.clone();

    let clone = sb.dir.join("clone");
    copy_dir(&sb.project(), &clone);
    let run_in_clone = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_context-init"))
            .args(args)
            .current_dir(&clone)
            .env("HOME", sb.home())
            .env("XDG_CONFIG_HOME", sb.home().join(".config"))
            .env("XDG_DATA_HOME", sb.data_home())
            .env("XDG_CACHE_HOME", sb.home().join(".cache"))
            .env("NO_COLOR", "1")
            .output()
            .unwrap()
    };
    let pack = run_in_clone(&["pack", &id, ".", "--compress"]);
    assert!(pack.status.success(), "{}{}", stdout(&pack), stderr(&pack));
    let check = run_in_clone(&["check", ".", "--exit-code"]);
    assert!(
        check.status.success(),
        "{}{}",
        stdout(&check),
        stderr(&check)
    );
    let all = format!("{}{}", stdout(&check), stderr(&check));
    assert!(!all.contains("init"), "{all}");
}

#[test]
fn cli_removed_ai_flag_errors() {
    let sb = Sandbox::new("ai_flag");
    sb.write_fixture();
    let out = sb.run(&["init", ".", "--ai"]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("--ai"), "{}", stderr(&out));
}

#[test]
fn cli_role_flag_parses() {
    let sb = Sandbox::new("role");
    sb.write_fixture();
    let ok = sb.run(&["--role", "init=none", "init", ".", "--compact"]);
    assert!(ok.status.success(), "{}{}", stdout(&ok), stderr(&ok));
    let bad = sb.run(&["--role", "bogus=x", "init", ".", "--compact", "--force"]);
    assert!(!bad.status.success());
    assert!(
        stderr(&bad).to_lowercase().contains("role"),
        "{}",
        stderr(&bad)
    );
}

#[test]
fn cli_pack_compress_outputs_xml() {
    let sb = Sandbox::new("pack");
    sb.write_fixture();
    assert!(sb.run(&["init", ".", "--compact"]).status.success());
    let index_path = sb.project().join(".context-init/knowledge/L0_index.json");
    let index = ci_core::storage::L0Index::load_from_file(&index_path).unwrap();
    let id = index.subsystems[0].id.clone();
    let out = sb.run(&["pack", &id, ".", "--compress", "--style", "xml"]);
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    assert!(
        stdout(&out).trim_start().starts_with('<'),
        "{}",
        stdout(&out)
    );
}

#[test]
fn cli_pack_compress_outputs_compact_by_default() {
    let sb = Sandbox::new("pack_compact");
    sb.write_fixture();
    assert!(sb.run(&["init", ".", "--compact"]).status.success());
    let index_path = sb.project().join(".context-init/knowledge/L0_index.json");
    let index = ci_core::storage::L0Index::load_from_file(&index_path).unwrap();
    let id = index.subsystems[0].id.clone();
    let out = sb.run(&["pack", &id, ".", "--compress"]);
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    assert!(stdout(&out).starts_with("=== "), "{}", stdout(&out));
}

#[test]
fn cli_pack_files_filter_and_validation() {
    let sb = Sandbox::new("pack_files");
    sb.write_fixture();
    assert!(sb.run(&["init", ".", "--compact"]).status.success());
    let none = sb.run(&["pack", "all", ".", "--files", "no_such_file.zzz"]);
    assert!(!none.status.success());
    assert!(
        stderr(&none).contains("No files matched"),
        "{}",
        stderr(&none)
    );
    let abs = sb.run(&["pack", "all", ".", "--filter", "/etc/passwd"]);
    assert!(!abs.status.success(), "{}", stdout(&abs));
    let mode = sb.run(&["pack", "all", ".", "--mode", "bogus"]);
    assert!(!mode.status.success());
    let ok = sb.run(&["pack", "all", ".", "--files", "*.rs", "--mode", "full"]);
    assert!(ok.status.success(), "{}{}", stdout(&ok), stderr(&ok));
}

/// `manyfiles/`: 20 source files, more than `key_files` holds.
fn write_many_files(root: &Path) {
    let dir = root.join("manyfiles");
    fs::create_dir_all(&dir).unwrap();
    for i in 0..20 {
        fs::write(
            dir.join(format!("a{i}.rs")),
            format!("pub fn many_{i}() {{}}\n"),
        )
        .unwrap();
    }
}

/// Commits the project, builds its base and commits that too; `check` is then clean.
fn init_committed(sb: &Sandbox) {
    let root = sb.project();
    sb.git_in(&root, &["init", "-q"]);
    sb.git_in(&root, &["add", "-A"]);
    sb.git_in(&root, &["commit", "-q", "-m", "sources"]);
    let init = sb.run(&["init", ".", "--compact"]);
    assert!(init.status.success(), "{}", stderr(&init));
    sb.git_in(&root, &["add", "-A"]);
    sb.git_in(&root, &["commit", "-q", "-m", "base"]);
    assert_clean_check(sb);
}

fn assert_clean_check(sb: &Sandbox) {
    let check = sb.run(&["check", ".", "--exit-code", "--compact"]);
    assert!(
        check.status.success(),
        "{}{}",
        stdout(&check),
        stderr(&check)
    );
}

fn assert_drift_in(sb: &Sandbox, subsystem: &str) {
    let check = sb.run(&["check", ".", "--exit-code", "--compact"]);
    assert_eq!(check.status.code(), Some(1), "{}", stdout(&check));
    assert!(stdout(&check).contains(subsystem), "{}", stdout(&check));
}

#[test]
fn cli_check_reports_a_public_symbol_change_in_any_subsystem_file() {
    let sb = Sandbox::new("digest_drift");
    sb.write_fixture();
    write_many_files(&sb.project());
    fs::write(
        sb.project().join("manyfiles/a8.rs"),
        "pub fn many_8() {}\nfn hidden() -> u8 {\n    1\n}\n",
    )
    .unwrap();
    init_committed(&sb);

    fs::write(
        sb.project().join("manyfiles/a8.rs"),
        "pub fn many_8() {}\nfn hidden() -> u8 {\n    2\n}\n",
    )
    .unwrap();
    assert_clean_check(&sb);

    fs::write(sb.project().join("manyfiles/a9.rs"), "pub struct ZZ;\n").unwrap();
    assert_drift_in(&sb, "manyfiles");

    let update = sb.run(&["update", ".", "--compact"]);
    assert!(update.status.success(), "{}", stderr(&update));
    assert_clean_check(&sb);
    sb.git_in(&sb.project(), &["add", "-A"]);
    sb.git_in(&sb.project(), &["commit", "-q", "-m", "change"]);
    let again = sb.run(&["update", ".", "--compact"]);
    assert!(again.status.success(), "{}", stderr(&again));
    assert_eq!(sb.git_in(&sb.project(), &["status", "--porcelain"]), "");
}

#[test]
fn cli_check_reports_a_public_symbol_change_in_a_large_metadata_subsystem() {
    let sb = Sandbox::new("digest_drift_mdo");
    fs::create_dir_all(sb.project()).unwrap();
    metadata_fixture::write_billing_project(&sb.project());
    init_committed(&sb);

    fs::write(
        sb.project().join("src/Catalogs/In19/ManagerModule.bsl"),
        "Function Release() Export\n    Return 1;\nEndFunction\n",
    )
    .unwrap();
    assert_drift_in(&sb, "subsystem_billing");
}

#[test]
fn cli_pack_reaches_every_file_of_a_large_subsystem() {
    let sb = Sandbox::new("pack_many");
    sb.write_fixture();
    write_many_files(&sb.project());
    assert!(sb.run(&["init", ".", "--compact"]).status.success());
    let one = sb.run(&["pack", "manyfiles", ".", "--files", "manyfiles/a9.rs"]);
    assert!(one.status.success(), "{}{}", stdout(&one), stderr(&one));
    assert!(stdout(&one).contains("many_9"), "{}", stdout(&one));
    let toc = sb.run(&["pack", "manyfiles", ".", "--toc"]);
    assert!(toc.status.success(), "{}{}", stdout(&toc), stderr(&toc));
    let toc = stdout(&toc);
    assert!(
        toc.contains("[TOC] manyfiles (20 files, 5 listed by name at the end)\n"),
        "{toc}"
    );
    let (detailed, listed) = toc
        .split_once(
            "Other files (5); for symbols repeat with `files` set to a path or glob:\nmanyfiles/\n",
        )
        .unwrap_or_else(|| panic!("no list of other files: {toc}"));
    let others = non_key_files(&sb);
    assert_eq!(others.len(), 5, "{others:?}");
    for i in 0..20 {
        let name = format!("a{i}.rs");
        let path = format!("manyfiles/{name}");
        if others.contains(&path) {
            assert!(
                listed.contains(&format!("  {name} (1L)\n")),
                "{path}: {toc}"
            );
            assert!(!detailed.contains(&path), "{path}: {toc}");
        } else {
            assert!(
                detailed.contains(&format!("{path} (1L)\n")),
                "{path}: {toc}"
            );
        }
    }
    assert!(!listed.contains("pub fn"), "{toc}");
    let one = stdout(&sb.run(&["pack", "manyfiles", ".", "--toc", "--files", &others[0]]));
    assert!(one.contains("pub fn many_"), "{one}");
    assert!(!one.contains("Other files"), "{one}");
}

#[test]
fn cli_pack_takes_existing_paths_with_glob_characters_literally() {
    let sb = Sandbox::new("pack_literal");
    sb.write_fixture();
    let files = [
        ("web/[id]/p1.ts", "by_id"),
        ("web/[...slug]/p2.ts", "by_slug"),
        ("web/{a}.ts", "by_brace"),
        ("web/[id/p.ts", "by_unclosed"),
        ("web/p1x.ts", "plain_one"),
        ("web/p2x.ts", "plain_two"),
        // What `web/[id]/p1.ts` would also match if read as a glob.
        ("web/i/p1.ts", "glob_neighbour"),
    ];
    for (path, name) in files {
        let full = sb.project().join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, format!("export function {name}() {{}}\n")).unwrap();
    }
    assert!(sb.run(&["init", ".", "--compact"]).status.success());
    let pack = |sub: &str, pattern: &str| sb.run(&["pack", sub, ".", "--toc", "--files", pattern]);

    // Full path, path suffix and name relative to the subsystem directory.
    for (pattern, name) in [
        ("web/[id]/p1.ts", "by_id"),
        ("[id]/p1.ts", "by_id"),
        ("web/[...slug]/p2.ts", "by_slug"),
        ("[...slug]/p2.ts", "by_slug"),
        ("web/{a}.ts", "by_brace"),
        ("{a}.ts", "by_brace"),
        ("web/[id/p.ts", "by_unclosed"),
        ("[id/p.ts", "by_unclosed"),
    ] {
        let out = pack("all", pattern);
        assert!(out.status.success(), "{pattern}: {}", stderr(&out));
        let out = stdout(&out);
        assert!(out.contains("(1 files)"), "{pattern}: {out}");
        assert!(out.contains(name), "{pattern}: {out}");
    }

    // Real patterns keep their glob meaning.
    let globbed = stdout(&pack("all", "p[12]x.ts"));
    assert!(globbed.contains("plain_one"), "{globbed}");
    assert!(globbed.contains("plain_two"), "{globbed}");

    let invalid = pack("all", "web/[nope/p.ts");
    assert!(!invalid.status.success());
    assert!(
        stderr(&invalid).contains("Invalid file pattern"),
        "{}",
        stderr(&invalid)
    );

    // A file of another subsystem is reported with its owner.
    for pattern in ["web/[id]/p1.ts", "web/[id/p.ts"] {
        let other = pack("src", pattern);
        assert!(!other.status.success(), "{pattern}: {}", stdout(&other));
        assert!(
            stderr(&other).contains("belong to subsystem(s)"),
            "{pattern}: {}",
            stderr(&other)
        );
    }
}

/// Files of the `manyfiles` subsystem that are not among its key files, in index order.
fn non_key_files(sb: &Sandbox) -> Vec<String> {
    let index_path = sb.project().join(".context-init/knowledge/L0_index.json");
    let index = ci_core::storage::L0Index::load_from_file(&index_path).unwrap();
    let sub = index
        .subsystems
        .iter()
        .find(|s| s.id == "manyfiles")
        .expect("manyfiles");
    sub.files
        .iter()
        .map(|f| f.path.clone())
        .filter(|p| !sub.key_files.contains(p))
        .collect()
}

#[test]
fn cli_pack_toc_pages_reach_the_last_listed_file() {
    let sb = Sandbox::new("pack_toc_pages");
    sb.write_fixture();
    write_many_files(&sb.project());
    assert!(sb.run(&["init", ".", "--compact"]).status.success());
    let last = non_key_files(&sb).pop().expect("a non-key file");
    let line = format!("  {} (1L)", last.trim_start_matches("manyfiles/"));
    let base = ["pack", "manyfiles", ".", "--toc", "--max-lines", "8"];
    let mut pages = run_ok(&sb, &base);
    assert!(!pages.contains(&line), "{pages}");
    let mut page = pages.clone();
    for _ in 0..20 {
        let Some(cursor) = page
            .split("--cursor \"")
            .nth(1)
            .and_then(|t| t.split('"').next())
            .filter(|c| !c.is_empty())
        else {
            break;
        };
        page = run_ok(&sb, &[&base[..], &["--cursor", cursor]].concat());
        pages.push_str(&page);
    }
    assert!(pages.contains(&line), "{pages}");
}

#[test]
fn cli_search_finds_a_symbol_declared_outside_the_key_files() {
    let sb = Sandbox::new("search_declared");
    sb.write_fixture();
    write_many_files(&sb.project());
    assert!(sb.run(&["init", ".", "--compact"]).status.success());
    let path = non_key_files(&sb).pop().expect("a non-key file");
    let n = path
        .trim_start_matches("manyfiles/a")
        .trim_end_matches(".rs");
    let out = run_ok(&sb, &["search", &format!("many_{n}"), "."]);
    let first = out.split("### `").nth(1).unwrap_or_default();
    assert!(first.starts_with("manyfiles`"), "{out}");
    assert!(
        first.contains(&format!("**Declared in:** `{path}:1`")),
        "{out}"
    );
}

#[test]
fn cli_pack_file_as_path_names_files_syntax() {
    let sb = Sandbox::new("pack_file_path");
    sb.write_fixture();
    assert!(sb.run(&["init", ".", "--compact"]).status.success());
    let out = sb.run(&["pack", "all", "--files", "src/api/mod.rs", "src/main.rs"]);
    assert!(!out.status.success(), "{}", stdout(&out));
    let err = stderr(&out);
    assert!(err.contains("is a file"), "{err}");
    assert!(err.contains("--files a.rs --files b.rs"), "{err}");
    assert!(err.contains("--files a.rs,b.rs"), "{err}");
}

#[test]
fn cli_pack_foreign_file_names_owning_subsystem() {
    let sb = Sandbox::new("pack_foreign_file");
    sb.write_fixture();
    assert!(sb.run(&["init", ".", "--compact"]).status.success());
    let index_path = sb.project().join(".context-init/knowledge/L0_index.json");
    let index = ci_core::storage::L0Index::load_from_file(&index_path).unwrap();
    let owns = |s: &ci_core::storage::SubsystemInfo, p: &str| {
        s.files.iter().any(|f| f.path == p) || s.key_files.iter().any(|k| k == p)
    };
    let owner = index
        .subsystems
        .iter()
        .find(|s| owns(s, "src/engine/mod.rs"))
        .expect("engine owner");
    let other = index
        .subsystems
        .iter()
        .find(|s| !owns(s, "src/engine/mod.rs") && !s.files.is_empty())
        .expect("other subsystem");
    let out = sb.run(&["pack", &other.id, ".", "--files", "src/engine/mod.rs"]);
    assert!(!out.status.success(), "{}", stdout(&out));
    let err = stderr(&out);
    assert!(err.contains(&format!("'{}'", owner.id)), "{err}");
}

/// Fixture with large struct bodies (`models`) and doc/import-heavy code (`notes`).
fn write_budget_fixture(sb: &Sandbox) {
    sb.write_fixture();
    let root = sb.project();
    let main = "mod api;\nmod engine;\nmod models;\nmod notes;\nmod store;\nfn main() {}\n";
    fs::write(root.join("src/main.rs"), main).unwrap();
    let mut models = String::new();
    for i in 0..25 {
        models.push_str(&format!("pub struct Model{i} {{\n"));
        for j in 0..4 {
            models.push_str(&format!("    pub m{i}_f{j}: u32,\n"));
        }
        models.push_str("}\n\n");
    }
    fs::create_dir_all(root.join("src/models")).unwrap();
    fs::write(root.join("src/models/mod.rs"), models).unwrap();
    let mut notes = String::new();
    for i in 0..30 {
        notes.push_str(&format!("use std::collections::HashMap as Map{i};\n"));
    }
    for i in 0..30 {
        notes.push_str(&format!("/// Note line {i}.\n"));
    }
    notes.push_str("pub fn noted() -> u32 {\n    1\n}\n");
    fs::create_dir_all(root.join("src/notes")).unwrap();
    fs::write(root.join("src/notes/mod.rs"), notes).unwrap();
}

/// Extracts the `cur_...` value from a `--cursor "cur_..."` hint.
fn extract_cursor(text: &str) -> Option<String> {
    let start = text.find("--cursor \"")? + "--cursor \"".len();
    let end = text[start..].find('"')?;
    Some(text[start..start + end].to_string())
}

/// Follows the `--cursor` hints of `args` to the end, checking the line limit of every page.
fn follow_pages(sb: &Sandbox, args: &[&str], max_lines: usize) -> Vec<String> {
    let mut cursor: Option<String> = None;
    let mut pages = Vec::new();
    loop {
        let mut page_args = args.to_vec();
        if let Some(c) = &cursor {
            page_args.extend(["--cursor", c.as_str()]);
        }
        let out = sb.run(&page_args);
        assert!(out.status.success(), "{args:?}: {}", stderr(&out));
        let text = stdout(&out);
        let lines = text.lines().count();
        assert!(lines <= max_lines, "{args:?}: {lines} lines:\n{text}");
        cursor = extract_cursor(&text);
        pages.push(text);
        if cursor.is_none() {
            return pages;
        }
        assert!(pages.len() < 60, "pagination does not terminate");
    }
}

fn fence_count(text: &str) -> usize {
    text.lines()
        .filter(|l| l.trim_start().starts_with("```"))
        .count()
}

#[test]
fn cli_pack_max_lines_closes_code_fence_within_budget() {
    let sb = Sandbox::new("pack_max_lines");
    write_budget_fixture(&sb);
    assert!(sb.run(&["init", ".", "--compact"]).status.success());
    let base = [
        "pack",
        "all",
        ".",
        "--style",
        "markdown",
        "--no-compress",
        "--max-lines",
        "25",
    ];
    let pages = follow_pages(&sb, &base, 25);
    for text in &pages {
        assert_eq!(fence_count(text) % 2, 0, "unbalanced fences:\n{text}");
    }
    assert!(pages.len() >= 2, "expected several pages");
    assert!(pages[0].contains("--cursor \"cur_"), "{}", pages[0]);
    let all = pages.concat();
    for field in ["m0_f0", "m12_f2", "m24_f3", "Note line 29"] {
        assert!(all.contains(field), "missing {field}");
    }

    // A cursor issued for another query is rejected.
    let first = extract_cursor(&pages[0]).unwrap();
    let other = sb.run(&[
        "pack",
        "all",
        ".",
        "--style",
        "compact",
        "--no-compress",
        "--max-lines",
        "25",
        "--cursor",
        &first,
    ]);
    assert!(!other.status.success(), "{}", stdout(&other));
    assert!(stderr(&other).contains("cursor"), "{}", stderr(&other));
}

#[test]
fn cli_pack_max_lines_degrades_full_to_compact_and_toc() {
    let sb = Sandbox::new("pack_ladder");
    write_budget_fixture(&sb);
    assert!(sb.run(&["init", ".", "--compact"]).status.success());

    let unbounded = sb.run(&["pack", "all", ".", "--style", "markdown"]);
    assert!(unbounded.status.success());
    assert!(stdout(&unbounded).lines().count() > 40);

    // Markdown is too long, compact strips docs/imports and fits.
    let compact = sb.run(&[
        "pack",
        "all",
        ".",
        "--style",
        "markdown",
        "--files",
        "src/notes/mod.rs",
        "--max-lines",
        "40",
    ]);
    assert!(compact.status.success(), "{}", stderr(&compact));
    let text = stdout(&compact);
    assert!(text.lines().count() <= 40, "{text}");
    assert!(text.contains("[auto-compressed"), "{text}");
    assert!(!text.contains("[auto-toc"), "{text}");
    assert!(text.contains("noted"), "{text}");

    // Many structs keep compact output too long: fall back to the TOC.
    let toc = sb.run(&[
        "pack",
        "all",
        ".",
        "--style",
        "markdown",
        "--files",
        "src/models/mod.rs",
        "--max-lines",
        "40",
    ]);
    assert!(toc.status.success(), "{}", stderr(&toc));
    let text = stdout(&toc);
    assert!(text.lines().count() <= 40, "{text}");
    assert!(text.contains("[auto-toc"), "{text}");
    assert!(text.contains("Model24"), "{text}");
    assert!(!text.contains("m24_f3"), "{text}");

    // Without a budget, `-o` / stdout output is not degraded.
    let full = sb.run(&["pack", "all", ".", "--style", "markdown", "--no-compress"]);
    assert!(stdout(&full).contains("m24_f3"));
    assert!(!stdout(&full).contains("[auto-"));
}

/// Fixture with one file long enough for three default pages, compressed or not.
fn write_long_fixture(sb: &Sandbox) {
    write_budget_fixture(sb);
    let long: String = (0..1000)
        .map(|i| format!("pub fn item{i}() -> u32 {{ {i} }}\n"))
        .collect();
    fs::create_dir_all(sb.project().join("src/long")).unwrap();
    fs::write(sb.project().join("src/long/mod.rs"), long).unwrap();
    let main = sb.project().join("src/main.rs");
    let src = fs::read_to_string(&main).unwrap();
    fs::write(main, format!("mod long;\n{src}")).unwrap();
}

fn run_ok(sb: &Sandbox, args: &[&str]) -> String {
    let out = sb.run(args);
    assert!(out.status.success(), "{args:?}: {}", stderr(&out));
    stdout(&out)
}

#[test]
fn cli_pack_files_without_budget_comes_in_pages() {
    let sb = Sandbox::new("pack_files_pages");
    write_long_fixture(&sb);
    run_ok(&sb, &["init", ".", "--compact"]);
    let base = ["pack", "all", ".", "--files", "src/long/mod.rs"];

    let styles: [&[&str]; 3] = [&["--no-compress"], &[], &["--style", "markdown"]];
    for extra in styles {
        let args = [&base[..], extra].concat();
        let whole = run_ok(&sb, &[&args[..], &["--max-lines", "0"]].concat());
        assert!(whole.lines().count() > 800, "{extra:?}: fixture too short");
        assert!(extract_cursor(&whole).is_none(), "{extra:?}");
        assert!(whole.contains("item999"), "{extra:?}");

        let mut pages = follow_pages(&sb, &args, 400);
        let last = pages.len() - 1;
        for page in &mut pages[..last] {
            let hint = page.trim_end().rfind('\n').map_or(0, |i| i + 1);
            assert!(
                page[hint..].contains("--cursor \"cur_"),
                "{extra:?}: {page}"
            );
            page.truncate(hint);
        }
        assert!(pages.len() >= 3, "{extra:?}: {} pages", pages.len());
        assert!(!pages[0].starts_with("[auto-"), "{extra:?}: {}", pages[0]);
        // Markdown pages close and reopen the code fence, so only the others concatenate.
        if !extra.contains(&"markdown") {
            assert_eq!(pages.concat(), whole, "{extra:?}");
        }
        let all = pages.concat();
        for i in [0, 399, 400, 799, 999] {
            let name = format!("item{i}(");
            assert_eq!(all.matches(&name).count(), 1, "{extra:?}: {name}");
        }
    }

    // `-o` writes everything at once.
    let whole = run_ok(&sb, &[&base[..], &["--max-lines", "0"]].concat());
    run_ok(&sb, &[&base[..], &["-o", "out.txt"]].concat());
    let file = fs::read_to_string(sb.project().join("out.txt")).unwrap();
    assert_eq!(file, whole);

    // An explicit budget still degrades the level of detail.
    let small = run_ok(&sb, &[&base[..], &["--max-lines", "40"]].concat());
    assert!(
        small.starts_with("[auto-toc") || small.starts_with("[auto-compressed"),
        "{small}"
    );

    // Without `--files` there is no default limit.
    let all = run_ok(&sb, &["pack", "all", ".", "--no-compress"]);
    assert!(all.lines().count() > 400);
    assert!(extract_cursor(&all).is_none());
}

#[test]
fn cli_pack_output_dash_is_stdout() {
    let sb = Sandbox::new("pack_output_dash");
    write_long_fixture(&sb);
    run_ok(&sb, &["init", ".", "--compact"]);
    let dash = sb.project().join("-");
    let files = ["pack", "all", ".", "--files", "src/long/mod.rs"];
    let all = ["pack", "all", "."];

    for base in [&all[..], &files[..]] {
        let plain = run_ok(&sb, base);
        for flag in [&["-o", "-"][..], &["--output=-"]] {
            let args = [base, flag].concat();
            assert_eq!(run_ok(&sb, &args), plain, "{args:?}");
            assert!(!dash.exists(), "{args:?} created a file");
        }
    }
    let paged = run_ok(&sb, &[&files[..], &["-o", "-"]].concat());
    assert!(extract_cursor(&paged).is_some(), "{paged}");

    // An explicit path still means a file.
    run_ok(&sb, &[&all[..], &["-o", "./-"]].concat());
    assert_eq!(fs::read_to_string(dash).unwrap(), run_ok(&sb, &all));
}

#[cfg(unix)]
#[test]
fn cli_pack_files_repomix_fallback_comes_in_pages() {
    let sb = Sandbox::new("pack_files_repomix");
    write_long_fixture(&sb);
    run_ok(&sb, &["init", ".", "--compact"]);
    let base = ["pack", "all", ".", "--files", "src/long/mod.rs"];

    // A failing repomix falls back to the built-in packer, paged like any other run;
    // a successful one is left alone.
    let bin = sb.dir.join("repomix-bin");
    fs::create_dir_all(&bin).unwrap();
    let script = bin.join("repomix");
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let repomix = [&base[..], &["--repomix", "--no-compress"]].concat();
    for code in [1, 0] {
        fs::write(
            &script,
            format!("#!/bin/sh\n[ {code} = 0 ] && echo fake\nexit {code}\n"),
        )
        .unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let out = sb.run_with_path(&repomix, &path);
        assert!(out.status.success(), "{}", stderr(&out));
        let text = stdout(&out);
        if code == 0 {
            assert_eq!(text, "fake\n");
        } else {
            let lines = text.lines().count();
            assert!(lines <= 400, "repomix fallback: {lines} lines");
            assert!(extract_cursor(&text).is_some(), "{text}");
        }
    }
}

#[test]
fn cli_check_exit_code_tracks_drift() {
    let sb = Sandbox::new("drift");
    sb.write_fixture();
    assert!(sb.run(&["init", ".", "--compact"]).status.success());
    assert!(sb
        .run(&["check", ".", "--exit-code", "--compact"])
        .status
        .success());

    let extra = sb.project().join("src/extra");
    fs::create_dir_all(&extra).unwrap();
    fs::write(extra.join("mod.rs"), "pub fn extra() {}\n").unwrap();
    let drift = sb.run(&["check", ".", "--exit-code", "--compact"]);
    assert_eq!(drift.status.code(), Some(1), "{}", stdout(&drift));
    assert!(stdout(&drift).contains("extra"), "{}", stdout(&drift));

    fs::remove_dir_all(&extra).unwrap();
    assert!(sb
        .run(&["check", ".", "--exit-code", "--compact"])
        .status
        .success());
}

#[test]
fn cli_legacy_mise_key_is_accepted_and_ignored() {
    // The tag must not contain the key name: `config show` prints sandbox paths.
    let sb = Sandbox::new("legacy_runner");
    sb.write_fixture();
    let root = sb.project();
    fs::write(
        root.join("mise.toml"),
        "[tasks.test]\nrun = \"cargo nextest run\"\n\n[tasks.ship]\nrun = \"true\"\n",
    )
    .unwrap();
    let run = |args: &[&str]| {
        let out = sb.run(args);
        assert!(
            out.status.success(),
            "{args:?}: {}{}",
            stdout(&out),
            stderr(&out)
        );
        stdout(&out)
    };

    run(&["init", "."]);
    let index = fs::read_to_string(root.join(".context-init/knowledge/L0_index.json")).unwrap();
    for command in ["mise run test", "mise run ship"] {
        assert!(index.contains(command), "{command}: {index}");
    }

    for value in [true, false] {
        fs::write(
            root.join(".context-init.toml"),
            format!("[integrations]\nmise = {value}\n"),
        )
        .unwrap();
        run(&["check", ".", "--exit-code", "--compact"]);
        for args in [&["config", "show"][..], &["config", "show", "--json"][..]] {
            let shown = run(args);
            assert!(!shown.contains("mise"), "{shown}");
        }
    }
}

#[test]
fn cli_check_exit_code_on_format_drift() {
    let sb = Sandbox::new("format_drift");
    sb.write_fixture();
    assert!(sb.run(&["init", ".", "--compact"]).status.success());
    let subsystems = sb.project().join(".context-init/knowledge/subsystems");
    let card = fs::read_dir(&subsystems)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|e| e == "md"))
        .expect("a card");
    let text = fs::read_to_string(&card).unwrap();
    let body = text.splitn(3, "---\n").nth(2).unwrap().to_string();
    fs::write(&card, body).unwrap();

    let out = sb.run(&["check", ".", "--exit-code", "--compact"]);
    assert_eq!(out.status.code(), Some(1), "{}", stdout(&out));
    assert!(
        stdout(&out).contains("missing OKF frontmatter"),
        "{}",
        stdout(&out)
    );
}

#[test]
fn cli_check_reports_only_upgrade_error_when_generator_newer() {
    let sb = Sandbox::new("newer_generator");
    sb.write_fixture();
    assert!(sb.run(&["init", ".", "--compact"]).status.success());
    let idx = sb.project().join(".context-init/knowledge/L0_index.json");
    let mut v: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&idx).unwrap()).unwrap();
    v["generator"]["version"] = serde_json::json!("99.0.0");
    fs::write(&idx, serde_json::to_string_pretty(&v).unwrap()).unwrap();
    fs::write(sb.project().join("src/extra.rs"), "pub fn x() {}\n").unwrap();

    let out = sb.run(&["check", ".", "--exit-code"]);
    assert!(!out.status.success());
    let all = format!("{}{}", stdout(&out), stderr(&out));
    assert!(
        all.contains("99.0.0") && all.contains("upgrade the binary"),
        "{all}"
    );
    assert!(
        !all.contains("untracked") && !all.contains("stale"),
        "{all}"
    );
    assert!(!all.contains("update"), "{all}");
    assert_eq!(all.trim().lines().count(), 1, "{all}");
}

#[test]
fn cli_config_validate_exit_codes() {
    let sb = Sandbox::new("cfg_validate");
    let ok = sb.run(&["config", "validate"]);
    assert!(ok.status.success(), "{}{}", stdout(&ok), stderr(&ok));

    fs::write(
        sb.project().join(".context-init.toml"),
        "max_response_tokens = 10\n",
    )
    .unwrap();
    let bad = sb.run(&["config", "validate"]);
    assert_eq!(bad.status.code(), Some(1));
    assert!(stdout(&bad).contains("64"), "{}", stdout(&bad));
}

#[test]
fn cli_warns_once_about_an_unknown_config_section() {
    let sb = Sandbox::new("cfg_unknown_section");
    let section = "[future.agent]\nmode = \"x\"\n";
    let global = sb.home().join(".config/context-init");
    fs::create_dir_all(&global).unwrap();
    fs::write(global.join("config.toml"), section).unwrap();
    fs::write(sb.project().join(".context-init.toml"), section).unwrap();

    let out = sb.run(&["config", "show"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let warnings = stderr(&out).matches("unknown config section").count();
    assert_eq!(warnings, 1, "{}", stderr(&out));
}

#[test]
fn cli_help_documents_model_aliases_and_deep() {
    const MODELS: [&str; 3] = ["[models.", "config init", "`none` for no LLM"];
    const DEEP: &str = "no LLM is involved";
    const EXAMPLE: [&str; 3] = [
        "[models.local]",
        "[roles]",
        "context-init init . --model local",
    ];
    let cases: [(&[&str], Vec<&str>); 4] = [
        (&["--help"], [&MODELS[..], &EXAMPLE].concat()),
        (&["init", "--help"], [&MODELS[..], &[DEEP]].concat()),
        (&["update", "--help"], [&MODELS[..], &[DEEP]].concat()),
        (
            &["config", "init", "--help"],
            [&MODELS[..], &EXAMPLE].concat(),
        ),
    ];
    let sb = Sandbox::new("help_models");
    let mut config_init_help = String::new();
    for (args, needles) in cases {
        let out = sb.run(args);
        assert!(out.status.success(), "{args:?}: {}", stderr(&out));
        let raw = stdout(&out);
        let text = raw.split_whitespace().collect::<Vec<_>>().join(" ");
        for needle in needles {
            assert!(text.contains(needle), "{args:?} misses {needle}: {text}");
        }
        if args.first() == Some(&"config") {
            config_init_help = raw;
        }
    }

    assert!(sb.run(&["config", "init", "--project"]).status.success());
    let written = fs::read_to_string(sb.project().join(".context-init.toml")).unwrap();
    assert!(written.contains("# `local` is an alias"), "{written}");

    let (_, example) = config_init_help.split_once("Example:").unwrap();
    let toml_lines: Vec<&str> = example
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with('[') || l.contains(" = "))
        .collect();
    assert!(!toml_lines.is_empty(), "{config_init_help}");
    for line in toml_lines {
        assert!(
            written.lines().any(|l| l.trim() == line),
            "the template lacks the example line {line}"
        );
    }
}

#[test]
fn cli_config_init_refuses_overwrite_without_force() {
    let sb = Sandbox::new("cfg_init");
    assert!(sb.run(&["config", "init"]).status.success());
    let global = sb.home().join(".config/context-init/config.toml");
    assert!(global.is_file());
    let again = sb.run(&["config", "init"]);
    assert!(!again.status.success());
    assert!(stderr(&again).contains("--force"), "{}", stderr(&again));
    assert!(sb.run(&["config", "init", "--force"]).status.success());

    assert!(sb.run(&["config", "init", "--project"]).status.success());
    assert!(sb.project().join(".context-init.toml").is_file());
}

#[test]
fn cli_config_show_lists_sources() {
    let sb = Sandbox::new("cfg_show");
    fs::write(
        sb.project().join(".context-init.toml"),
        "max_response_tokens = 3000\n",
    )
    .unwrap();
    let out = sb.run(&["config", "show"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains(".context-init.toml"), "{text}");
    assert!(text.contains("max_response_tokens = 3000"), "{text}");

    let json = sb.run(&["config", "show", "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(v["config"]["max_response_tokens"], 3000);
    assert_eq!(v["sources"].as_array().unwrap().len(), 1);
}

#[test]
fn cli_config_show_reports_value_origins() {
    let sb = Sandbox::new("cfg_origin");
    fs::write(
        sb.project().join(".context-init.toml"),
        "max_response_tokens = 3000\n[scope]\nexclude = [\"a\", \"b\"]\n",
    )
    .unwrap();
    let out = sb.run(&["config", "show"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(
        text.contains("max_response_tokens = 3000  # project"),
        "{text}"
    );
    assert!(text.contains("language = \"ru\"  # default"), "{text}");
    assert!(
        text.contains("# origin after each key: default < global < project < env < --config < cli"),
        "{text}"
    );

    let json = sb.run(&["config", "show", "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    let shown: serde_json::Value = toml::from_str(&text).unwrap();
    assert_eq!(shown, v["config"], "{text}");

    fn leaves(prefix: &str, value: &serde_json::Value, out: &mut Vec<String>) {
        match value.as_object() {
            Some(map) => {
                for (k, v) in map {
                    let dot = if prefix.is_empty() { "" } else { "." };
                    leaves(&format!("{prefix}{dot}{k}"), v, out);
                }
            }
            None => out.push(prefix.to_string()),
        }
    }
    let mut expected = Vec::new();
    leaves("", &v["config"], &mut expected);
    expected.sort();
    let mut actual: Vec<String> = v["origins"]
        .as_object()
        .expect("origins object")
        .keys()
        .cloned()
        .collect();
    actual.sort();
    assert_eq!(actual, expected);
    assert_eq!(v["origins"]["max_response_tokens"], "project");
    assert_eq!(v["origins"]["scope.include"], "project");
    assert_eq!(v["origins"]["language"], "default");
}

#[test]
fn cli_config_show_warns_about_roles_without_llm() {
    let sb = Sandbox::new("cfg_warn");
    for args in [&["config", "show"][..], &["config", "show", "--json"][..]] {
        let out = sb.run(args);
        let err = stderr(&out);
        assert!(
            err.contains("context-init: warning: no LLM for roles init, update, task, search: their chain is \"none\""),
            "{err}"
        );
        assert!(!stdout(&out).contains("warning:"), "{}", stdout(&out));
    }

    let config = sb.project().join(".context-init.toml");
    let model = "[models.local]\nkind = \"ollama\"\n[roles]\ninit = [\"local\"]\nupdate = [\"local\"]\ntask = [\"local\"]\n";
    fs::write(&config, model).unwrap();
    let err = stderr(&sb.run(&["config", "show"]));
    assert!(err.contains("no LLM for roles search:"), "{err}");

    fs::write(&config, format!("{model}search = [\"local\"]\n")).unwrap();
    let err = stderr(&sb.run(&["config", "show"]));
    assert!(!err.contains("no LLM"), "{err}");
}

#[test]
fn cli_config_show_lists_extra_config_file() {
    let sb = Sandbox::new("cfg_extra");
    let extra = sb.dir.join("extra.toml");
    fs::write(&extra, "language = \"en\"\n").unwrap();
    let extra = extra.to_str().unwrap();
    let out = sb.run(&["--config", extra, "config", "show", "--json"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["sources"], serde_json::json!([extra]));
    assert_eq!(v["origins"]["language"], "--config");
}

#[test]
fn cli_config_path_lists_storage() {
    let sb = Sandbox::new("cfg_path");
    let out = sb.run(&["config", "path"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        stdout(&out).contains("project_storage_dir:"),
        "{}",
        stdout(&out)
    );
}

fn exe_path() -> PathBuf {
    fs::canonicalize(env!("CARGO_BIN_EXE_context-init")).unwrap()
}

#[test]
fn cli_setup_dry_run_prints_diff_and_writes_nothing() {
    let sb = Sandbox::new("setup_dry");
    let out = sb.run(&["setup", "codex"]);
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("config.toml") && text.contains("+"), "{text}");
    assert!(text.contains("--write"), "{text}");
    assert!(!sb.home().join(".codex").exists());
}

#[test]
fn cli_setup_claude_code_and_antigravity_point_to_the_plugin() {
    let sb = Sandbox::new("setup_plugin");
    fs::write(sb.home().join(".claude.json"), "{\"numStartups\": 3}\n").unwrap();
    for write in [false, true] {
        for (harness, commands) in [
            (
                "claude-code",
                &[
                    "claude plugin marketplace add gidragir/context-init",
                    "claude plugin install context-init@context-init",
                ][..],
            ),
            (
                "antigravity",
                &["git clone https://github.com/gidragir/context-init ~/.gemini/config/plugins/context-init"][..],
            ),
        ] {
            let mut args = vec!["setup", harness];
            if write {
                args.push("--write");
            }
            let out = sb.run(&args);
            assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
            let text = stdout(&out);
            for command in commands {
                assert!(text.lines().any(|l| l.trim() == *command), "{text}");
            }
        }
    }
    assert_eq!(
        fs::read_to_string(sb.home().join(".claude.json")).unwrap(),
        "{\"numStartups\": 3}\n"
    );
    assert!(!sb.home().join(".claude").exists());
    assert!(!sb.home().join(".gemini").exists());
}

#[test]
fn setup_writes_subagent_section() {
    let sb = Sandbox::new("setup_subagents");
    let out = sb.run(&["setup", "codex", "--write"]);
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    let config = fs::read_to_string(sb.home().join(".codex/config.toml")).unwrap();
    // Windows canonical paths carry a `\\?\` prefix that the config does not.
    let exe = exe_path().to_string_lossy().replace(r"\\?\", "");
    assert!(config.contains(&exe), "{config}");
    let rules = fs::read_to_string(sb.home().join(".codex/AGENTS.md")).unwrap();
    assert!(
        rules.contains("Subagents and scripts"),
        "expected 'Subagents and scripts' in AGENTS.md, got:\n{rules}"
    );
}

#[test]
fn cli_setup_all_skips_absent_harnesses() {
    let sb = Sandbox::new("setup_all");
    fs::create_dir_all(sb.home().join(".cursor")).unwrap();
    let out = sb.run(&["setup", "all", "--write"]);
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    assert!(sb.home().join(".cursor/mcp.json").is_file());
    assert!(!sb.home().join(".codex").exists());
    assert!(!sb.home().join(".gemini").exists());
    // `$HOME` always exists; claude-code counts as installed only with `~/.claude`.
    assert!(!sb.home().join(".claude.json").exists());
    assert!(stdout(&out).contains("User Rules"), "{}", stdout(&out));
}

#[test]
fn cli_setup_all_detects_claude_code_by_its_dir() {
    let sb = Sandbox::new("setup_all_claude");
    fs::create_dir_all(sb.home().join(".claude")).unwrap();
    fs::create_dir_all(sb.home().join(".codex")).unwrap();
    let out = sb.run(&["setup", "all", "--write"]);
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    assert!(
        stdout(&out).contains("claude plugin install context-init@context-init"),
        "{}",
        stdout(&out)
    );
    assert!(sb.home().join(".codex/config.toml").is_file());
    assert!(!sb.home().join(".claude.json").exists());
}

#[test]
fn cli_setup_write_twice_no_second_backup() {
    let sb = Sandbox::new("setup_twice");
    fs::create_dir_all(sb.home().join(".codex")).unwrap();
    fs::write(
        sb.home().join(".codex/config.toml"),
        "# mine\nmodel = \"o3\"\n",
    )
    .unwrap();
    assert!(sb.run(&["setup", "codex", "--write"]).status.success());
    let backups = |sb: &Sandbox| {
        fs::read_dir(sb.home().join(".codex"))
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".bak."))
            .count()
    };
    assert_eq!(backups(&sb), 1);
    let again = sb.run(&["setup", "codex", "--write"]);
    assert!(again.status.success());
    assert_eq!(backups(&sb), 1, "{}", stdout(&again));
    let agents = fs::read_to_string(sb.home().join(".codex/AGENTS.md")).unwrap();
    assert_eq!(agents.matches("<!-- context-init:begin -->").count(), 1);
    assert!(fs::read_to_string(sb.home().join(".codex/config.toml"))
        .unwrap()
        .contains("# mine"));
}

impl Sandbox {
    fn run_with_path(&self, args: &[&str], path: &str) -> Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_context-init"));
        cmd.args(args)
            .current_dir(self.project())
            .env("HOME", self.home())
            .env("XDG_CONFIG_HOME", self.home().join(".config"))
            .env("XDG_DATA_HOME", self.data_home())
            .env("XDG_CACHE_HOME", self.home().join(".cache"))
            .env("NO_COLOR", "1")
            .env("PATH", path);
        for (k, _) in std::env::vars() {
            if k.starts_with("CONTEXT_INIT_") {
                cmd.env_remove(k);
            }
        }
        cmd.output().expect("run context-init")
    }

    fn enable_telemetry(&self) {
        let dir = self.home().join(".config/context-init");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("config.toml"), "[telemetry]\nenabled = true\n").unwrap();
    }

    fn seed_events(&self) {
        use ci_core::telemetry::{
            FeedbackSignal, JsonlTelemetrySink, TelemetryEvent, TelemetrySignal, TelemetrySink,
        };
        let sink = JsonlTelemetrySink::new(self.data_home(), true);
        for verdict in ["helpful", "stale"] {
            let signal = TelemetrySignal::Feedback(FeedbackSignal {
                tool: "context_pack".to_string(),
                verdict: verdict.to_string(),
                note: None,
            });
            sink.record(&TelemetryEvent::new("demo-project", signal))
                .unwrap();
        }
    }

    /// A directory holding a fake `gh` that logs its arguments.
    #[cfg(unix)]
    fn fake_gh_dir(&self) -> PathBuf {
        let bin = self.dir.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let log = self.dir.join("gh.log");
        let script = format!("#!/bin/sh\necho \"$@\" >> '{}'\nexit 0\n", log.display());
        let gh = bin.join("gh");
        fs::write(&gh, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&gh, fs::Permissions::from_mode(0o755)).unwrap();
        }
        bin
    }
}

#[test]
fn cli_telemetry_disabled_prints_hint() {
    let sb = Sandbox::new("tele_off");
    let out = sb.run(&["telemetry", "report"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        stdout(&out).contains("[telemetry]") && stdout(&out).contains("enabled = true"),
        "{}",
        stdout(&out)
    );
}

#[test]
fn cli_telemetry_report_renders_front_matter() {
    let sb = Sandbox::new("tele_report");
    sb.enable_telemetry();
    sb.seed_events();
    let out = sb.run(&["telemetry", "report"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stdout(&out).starts_with("---"), "{}", stdout(&out));
}

#[cfg(unix)]
#[test]
fn cli_telemetry_submit_uses_gh_when_available() {
    let sb = Sandbox::new("tele_gh");
    sb.enable_telemetry();
    sb.seed_events();
    let bin = sb.fake_gh_dir();
    let out = sb.run_with_path(
        &["telemetry", "report", "--submit", "--yes"],
        &bin.to_string_lossy(),
    );
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    let log = fs::read_to_string(sb.dir.join("gh.log")).unwrap();
    assert!(log.contains("issue create"), "{log}");
    assert!(log.contains("--label telemetry"), "{log}");
    assert!(log.contains("gidragir/context-init"), "{log}");
}

#[test]
fn cli_telemetry_submit_without_gh_prints_url() {
    let sb = Sandbox::new("tele_url");
    sb.enable_telemetry();
    sb.seed_events();
    let empty = sb.dir.join("empty-bin");
    fs::create_dir_all(&empty).unwrap();
    let out = sb.run_with_path(
        &["telemetry", "report", "--submit", "--yes"],
        &empty.to_string_lossy(),
    );
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        stdout(&out)
            .contains("https://github.com/gidragir/context-init/issues/new?labels=telemetry"),
        "{}",
        stdout(&out)
    );
}

#[test]
fn cli_telemetry_submit_non_tty_without_yes_aborts() {
    let sb = Sandbox::new("tele_notty");
    sb.enable_telemetry();
    sb.seed_events();
    let out = sb.run(&["telemetry", "report", "--submit"]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("--yes"), "{}", stderr(&out));
}

#[test]
fn cli_feedback_records_when_enabled() {
    let sb = Sandbox::new("fb_on");
    sb.enable_telemetry();
    let out = sb.run(&["feedback", "context_pack", "helpful", "--note", "great"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stdout(&out).contains("recorded"), "{}", stdout(&out));
    let dir = sb.data_home().join("context-init/telemetry");
    let jsonl: Vec<_> = fs::read_dir(&dir).unwrap().flatten().collect();
    assert_eq!(jsonl.len(), 1);
}

#[test]
fn cli_feedback_disabled_reports_not_recorded() {
    let sb = Sandbox::new("fb_off");
    let out = sb.run(&["feedback", "context_pack", "stale"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stdout(&out).contains("not recorded"), "{}", stdout(&out));
    assert!(!sb.data_home().join("context-init/telemetry").exists());
}

#[test]
fn cli_update_twice_leaves_git_clean() {
    let sb = Sandbox::new("git_clean");
    sb.write_fixture();
    let git = |args: &[&str]| sb.git_in(&sb.project(), args);
    git(&["init", "-q"]);
    assert!(sb.run(&["init", ".", "--compact"]).status.success());
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "kb"]);
    // Provenance is not content: the first commit changes nothing the cards say, so an
    // update after it writes nothing, and a second one too.
    assert!(sb.run(&["update", ".", "--compact"]).status.success());
    assert_eq!(git(&["status", "--porcelain"]), "");
    let out = sb.run(&["update", ".", "--compact"]);
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    assert_eq!(git(&["status", "--porcelain"]), "");
}

fn collect_text_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.file_name().is_some_and(|n| n == ".git") {
            continue;
        }
        if path.is_dir() {
            collect_text_files(&path, out);
        } else {
            out.push(path);
        }
    }
}

#[test]
fn cli_update_in_linked_worktree_uses_main_checkout_name() {
    let sb = Sandbox::new("wt_name");
    let main = sb.project();
    // No manifest with a project name: the name falls back to the directory name.
    fs::create_dir_all(main.join("app")).unwrap();
    fs::write(main.join("app/main.py"), "def main():\n    pass\n").unwrap();
    fs::create_dir_all(main.join("lib")).unwrap();
    fs::write(main.join("lib/util.py"), "def helper():\n    return 1\n").unwrap();
    let git = |args: &[&str]| sb.git_in(&main, args);
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "init"]);
    let wt = sb.dir.join("5-feat-worktree-dir");
    git(&["worktree", "add", "-q", "-b", "feat", wt.to_str().unwrap()]);

    let out = sb.run_in(&wt, &["init", ".", "--compact"]);
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    let out = sb.run_in(&wt, &["update", ".", "--compact"]);
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));

    let agents = fs::read_to_string(wt.join("AGENTS.md")).unwrap();
    assert!(agents.contains("`project`"), "{agents}");
    let mut files = Vec::new();
    collect_text_files(&wt, &mut files);
    for f in files {
        let Ok(text) = fs::read_to_string(&f) else {
            continue;
        };
        assert!(
            !text.contains("5-feat-worktree-dir"),
            "worktree dir name leaked into {f:?}"
        );
    }
}

#[cfg(unix)]
#[test]
fn cli_update_in_linked_worktree_keeps_unchanged_summaries() {
    let sb = Sandbox::new("wt_stable");
    let main = sb.project();
    sb.write_fixture();
    fs::write(main.join("mise.toml"), "[tasks.test]\nrun = \"true\"\n").unwrap();
    let git = |args: &[&str]| sb.git_in(&main, args);
    git(&["init", "-q"]);
    let out = sb.run(&["init", ".", "--compact"]);
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));

    // A reachable model for `update` that would rewrite every summary it is asked about.
    let index = ci_core::storage::L0Index::load_from_file(&kb_index(&sb)).unwrap();
    let items: Vec<String> = index
        .subsystems
        .iter()
        .map(|s| {
            format!(
                r#"{{"id":"{}","name":"LLM","summary":"LLM rewrite","tags":[]}}"#,
                s.id
            )
        })
        .collect();
    let reply = sb.dir.join("llm_reply.json");
    fs::write(&reply, format!(r#"{{"subsystems":[{}]}}"#, items.join(","))).unwrap();
    fs::write(
        main.join(".context-init.toml"),
        format!(
            "touch_agents_md = true\n\n[models.mock]\nkind = \"command\"\ncommand = [\"cat\", {:?}]\n\n[roles]\nupdate = [\"mock\"]\n",
            reply.to_string_lossy()
        ),
    )
    .unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "kb"]);
    let wt = sb.dir.join("55-feat-worktree");
    git(&["worktree", "add", "-q", "-b", "feat", wt.to_str().unwrap()]);

    let generated = ["AGENTS.md", ".context-init/knowledge/cli/commands.md"];
    let update_and_diff = || {
        let out = sb.run_in(&wt, &["update", ".", "--compact", "--prune"]);
        assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
        sb.git_in(
            &wt,
            &["status", "--porcelain", "--", generated[0], generated[1]],
        )
    };
    for path in generated {
        assert!(wt.join(path).is_file(), "{path} missing");
    }
    assert_eq!(update_and_diff(), "", "clean worktree");

    // Editing a file without changing any subsystem's file set is not a reason to rewrite.
    let source = &index.subsystems[0].files[0].path;
    let mut text = fs::read_to_string(wt.join(source)).unwrap();
    text.push('\n');
    fs::write(wt.join(source), text).unwrap();
    assert_eq!(update_and_diff(), "", "locally modified worktree");
}

fn kb_index(sb: &Sandbox) -> PathBuf {
    sb.project().join(".context-init/knowledge/L0_index.json")
}

#[test]
fn cli_migrate_round_trip() {
    let sb = Sandbox::new("mig_round");
    sb.write_fixture();
    assert!(sb.run(&["init", ".", "--compact"]).status.success());
    let index = ci_core::storage::L0Index::load_from_file(&kb_index(&sb)).unwrap();
    let id = index.subsystems[0].id.clone();

    let out = sb.run(&["migrate", ".", "--to", "central", "--remove-source"]);
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    assert_eq!(central_indexes(&sb.data_home()).len(), 1);
    assert!(!kb_index(&sb).exists());
    let toml = fs::read_to_string(sb.project().join(".context-init.toml")).unwrap();
    assert!(toml.contains("storage = \"central\""), "{toml}");
    let pack = sb.run(&["pack", &id, ".", "--compress"]);
    assert!(pack.status.success(), "{}{}", stdout(&pack), stderr(&pack));

    let back = sb.run(&["migrate", ".", "--to", "repo", "--remove-source"]);
    assert!(back.status.success(), "{}{}", stdout(&back), stderr(&back));
    assert!(kb_index(&sb).is_file());
    assert!(central_indexes(&sb.data_home()).is_empty());
    let toml = fs::read_to_string(sb.project().join(".context-init.toml")).unwrap();
    assert!(toml.contains("storage = \"repo\""), "{toml}");
}

#[test]
fn cli_migrate_keeps_toml_comments() {
    let sb = Sandbox::new("mig_toml");
    sb.write_fixture();
    assert!(sb.run(&["init", ".", "--compact"]).status.success());
    fs::write(
        sb.project().join(".context-init.toml"),
        "# keep me\nlanguage = \"en\"\n",
    )
    .unwrap();
    let out = sb.run(&["migrate", ".", "--to", "central"]);
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    let toml = fs::read_to_string(sb.project().join(".context-init.toml")).unwrap();
    assert!(toml.contains("# keep me"), "{toml}");
    assert!(toml.contains("language = \"en\""), "{toml}");
    assert!(toml.contains("storage = \"central\""), "{toml}");
}

#[test]
fn cli_migrate_refuses_existing_target_without_force() {
    let sb = Sandbox::new("mig_force");
    sb.write_fixture();
    assert!(sb.run(&["init", ".", "--compact"]).status.success());
    assert!(sb
        .run(&["migrate", ".", "--to", "central"])
        .status
        .success());
    let toml = sb.project().join(".context-init.toml");
    fs::write(&toml, "storage = \"repo\"\n").unwrap();
    let again = sb.run(&["migrate", ".", "--to", "central"]);
    assert!(!again.status.success());
    assert!(stderr(&again).contains("--force"), "{}", stderr(&again));
    assert!(sb
        .run(&["migrate", ".", "--to", "central", "--force"])
        .status
        .success());
}

#[test]
fn cli_migrate_noop_when_already_in_mode() {
    let sb = Sandbox::new("mig_noop");
    sb.write_fixture();
    assert!(sb.run(&["init", ".", "--compact"]).status.success());
    let out = sb.run(&["migrate", ".", "--to", "repo"]);
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    assert!(
        stdout(&out).contains("already using storage = \"repo\""),
        "{}",
        stdout(&out)
    );
}

#[test]
fn cli_migrate_dry_run_writes_nothing() {
    let sb = Sandbox::new("mig_dry");
    sb.write_fixture();
    assert!(sb.run(&["init", ".", "--compact"]).status.success());
    let out = sb.run(&["migrate", ".", "--to", "central", "--dry-run"]);
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    assert!(stdout(&out).contains("L0_index.json"), "{}", stdout(&out));
    assert!(central_indexes(&sb.data_home()).is_empty());
    assert!(!sb.project().join(".context-init.toml").exists());
}

#[test]
fn cli_init_rejects_unknown_model_alias() {
    let sb = Sandbox::new("bad_model");
    sb.write_fixture();
    let out = sb.run(&["init", ".", "--model", "nosuch"]);
    assert!(!out.status.success(), "{}{}", stdout(&out), stderr(&out));
    assert!(
        stderr(&out).contains("Unknown model alias 'nosuch'"),
        "{}",
        stderr(&out)
    );
}

#[test]
fn cli_agents_md_fallback_commands_have_no_host_prefix() {
    let sb = Sandbox::new("agents_rtk");
    sb.write_fixture();
    let out = sb.run(&["init", ".", "--compact"]);
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    let agents = fs::read_to_string(sb.project().join("AGENTS.md")).unwrap();
    assert!(
        agents.contains("context-init pack <subsystem_id> --compress --max-lines 200"),
        "{agents}"
    );
    assert!(agents.contains("context-init check --compact"), "{agents}");
    assert!(!agents.contains("rtk"), "{agents}");
}

#[test]
fn cli_setup_all_write_aborts_before_any_write_if_one_harness_config_is_invalid() {
    let sb = Sandbox::new("setup_all_abort");
    let good = sb.home().join(".gemini/config/mcp_config.json");
    let bad = sb.home().join(".cursor/mcp.json");
    fs::create_dir_all(good.parent().unwrap()).unwrap();
    fs::create_dir_all(bad.parent().unwrap()).unwrap();
    fs::write(&good, "{}\n").unwrap();
    fs::write(&bad, "{bad").unwrap();
    let out = sb.run(&["setup", "all", "--write"]);
    assert_eq!(
        out.status.code(),
        Some(1),
        "{}{}",
        stdout(&out),
        stderr(&out)
    );
    assert_eq!(fs::read_to_string(&good).unwrap(), "{}\n");
    let siblings: Vec<_> = fs::read_dir(good.parent().unwrap())
        .unwrap()
        .flatten()
        .collect();
    assert_eq!(siblings.len(), 1, "unexpected files: {siblings:?}");
}

#[test]
fn workspace_task_runner_and_packaging_metadata_invariants() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mise: toml::Value = fs::read_to_string(root.join("mise.toml"))
        .expect("mise.toml must exist")
        .parse()
        .expect("mise.toml is valid TOML");
    for task in ["build", "test", "lint", "fmt", "check", "dist", "audit"] {
        assert!(
            mise["tasks"].get(task).is_some(),
            "missing mise task {task}"
        );
    }
    let lefthook = fs::read_to_string(root.join("lefthook.yml")).unwrap();
    assert!(!lefthook.contains("sync-binary"), "{lefthook}");

    let manifest = fs::read_to_string(root.join("Cargo.toml")).unwrap();
    assert!(manifest.contains("[package.metadata.binstall]"));
    assert!(manifest.contains("license = \"MIT\""));
    for krate in ["ci-core", "ci-llm", "ci-mcp"] {
        let m = fs::read_to_string(root.join("crates").join(krate).join("Cargo.toml")).unwrap();
        assert!(m.contains("license.workspace = true"), "{krate}");
        assert!(m.contains("repository.workspace = true"), "{krate}");
    }
}

#[test]
fn ci_and_release_configuration_files_exist_and_cover_d26_d27() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let ci = fs::read_to_string(root.join(".github/workflows/ci.yml")).expect("ci.yml");
    for needle in [
        "ubuntu-latest",
        "windows-latest",
        "Swatinem/rust-cache",
        "clippy",
        "nextest",
        "regression_benchmark",
    ] {
        assert!(ci.contains(needle), "ci.yml lacks {needle}");
    }
    let dist: toml::Value = fs::read_to_string(root.join("dist-workspace.toml"))
        .expect("dist-workspace.toml")
        .parse()
        .unwrap();
    let text = dist.to_string();
    for needle in [
        "x86_64-unknown-linux-musl",
        "aarch64-unknown-linux-musl",
        "x86_64-pc-windows-msvc",
        "gidragir/homebrew-tap",
    ] {
        assert!(text.contains(needle), "dist-workspace.toml lacks {needle}");
    }
    fs::read_to_string(root.join("release-plz.toml"))
        .expect("release-plz.toml")
        .parse::<toml::Value>()
        .unwrap();
    for wf in ["release-plz.yml", "release.yml"] {
        assert!(root.join(".github/workflows").join(wf).is_file(), "{wf}");
    }
}

#[test]
fn cli_init_with_scope_flags_persists_scope_and_filters_subsystems() {
    let sb = Sandbox::new("scope_flags");
    sb.write_fixture();
    let root = sb.project();
    for (rel, text) in [
        ("crates/ci-core/src/lib.rs", "pub fn core() {}\n"),
        ("crates/ci-core/tests/it.rs", "fn it() {}\n"),
        ("crates/other/src/lib.rs", "pub fn other() {}\n"),
    ] {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }
    let out = sb.run(&[
        "init",
        ".",
        "--compact",
        "--include",
        "crates/ci-core/**",
        "--exclude",
        "**/tests/**",
        "--ext",
        "rs",
    ]);
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    let toml = fs::read_to_string(root.join(".context-init.toml")).unwrap();
    assert!(
        toml.contains("[scope]") && toml.contains("crates/ci-core/**"),
        "{toml}"
    );
    let index = fs::read_to_string(root.join(".context-init/knowledge/L0_index.json")).unwrap();
    assert!(index.contains("crates/ci-core/src/lib.rs"), "{index}");
    for forbidden in ["crates/other", "src/api", "tests/it.rs"] {
        assert!(
            !index.contains(forbidden),
            "{forbidden} leaked into {index}"
        );
    }

    let scan = sb.run(&["scan", ".", "--json"]);
    assert!(scan.status.success(), "{}{}", stdout(&scan), stderr(&scan));
    let report: serde_json::Value = serde_json::from_str(&stdout(&scan)).unwrap();
    assert_eq!(report["total_files"], 1, "{report}");
}

#[test]
fn cli_init_with_invalid_glob_does_not_persist_scope() {
    let sb = Sandbox::new("bad_glob");
    sb.write_fixture();
    let out = sb.run(&["init", ".", "--compact", "--include", "[ab"]);
    assert!(!out.status.success(), "{}{}", stdout(&out), stderr(&out));
    assert!(!sb.project().join(".context-init.toml").exists());
}

#[test]
fn cli_task_prints_l1_digest_and_l2_target() {
    let sb = Sandbox::new("task_cli");
    sb.write_fixture();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(sb.project())
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", stderr(&out));
    };
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "base"]);
    fs::write(
        sb.project().join("src/api/mod.rs"),
        "pub struct Thing;\npub fn run_api() -> u32 {\n    2\n}\n",
    )
    .unwrap();
    git(&["commit", "-q", "-am", "feat: change api"]);
    let l1 = sb.run(&["task", ".", "--base", "HEAD~1"]);
    assert!(l1.status.success(), "{}{}", stdout(&l1), stderr(&l1));
    assert!(
        stdout(&l1).contains("feat: change api") && stdout(&l1).contains("run_api"),
        "{}",
        stdout(&l1)
    );
    let l2 = sb.run(&["task", ".", "--base", "HEAD~1", "--target", "run_api"]);
    assert!(stdout(&l2).contains("+    2"), "{}", stdout(&l2));
}

/// Points the variables the in-process MCP server reads at the sandbox, and restores them on drop.
struct IsolatedEnv(Vec<(String, Option<std::ffi::OsString>)>);

impl IsolatedEnv {
    fn enter(sb: &Sandbox) -> Self {
        let mut vars = vec![
            ("HOME".to_string(), Some(sb.home())),
            (
                "XDG_CONFIG_HOME".to_string(),
                Some(sb.home().join(".config")),
            ),
            ("XDG_DATA_HOME".to_string(), Some(sb.data_home())),
            ("XDG_CACHE_HOME".to_string(), Some(sb.home().join(".cache"))),
        ];
        vars.extend(
            std::env::vars_os()
                .filter_map(|(k, _)| k.into_string().ok())
                .filter(|k| k.starts_with("CONTEXT_INIT_"))
                .map(|k| (k, None)),
        );
        let saved = vars
            .into_iter()
            .map(|(key, value)| {
                let old = std::env::var_os(&key);
                match value {
                    Some(v) => std::env::set_var(&key, v),
                    None => std::env::remove_var(&key),
                }
                (key, old)
            })
            .collect();
        Self(saved)
    }
}

impl Drop for IsolatedEnv {
    fn drop(&mut self) {
        for (key, old) in &self.0 {
            match old {
                Some(v) => std::env::set_var(key, v),
                None => std::env::remove_var(key),
            }
        }
    }
}

#[tokio::test]
async fn cli_task_and_context_task_give_the_same_digest() {
    let sb = Sandbox::new("task_parity");
    let root = sb.project();
    sb.write_fixture();
    sb.git_in(&root, &["init", "-q"]);
    sb.git_in(&root, &["add", "-A"]);
    sb.git_in(&root, &["commit", "-q", "-m", "base"]);
    let init = sb.run(&["init", "."]);
    assert!(init.status.success(), "{}", stderr(&init));
    fs::write(
        root.join("src/api/mod.rs"),
        "pub struct Thing;\npub fn run_api() -> u32 {\n    2\n}\n",
    )
    .unwrap();
    sb.git_in(&root, &["add", "-A"]);
    sb.git_in(&root, &["commit", "-q", "-m", "feat: change api"]);

    let cli = sb.run(&["task", ".", "--base", "HEAD~1"]);
    assert!(cli.status.success(), "{}", stderr(&cli));

    let _env = IsolatedEnv::enter(&sb);
    let mcp = ContextInitServer::new(Some(root.clone()))
        .task(Parameters(McpTaskParams {
            path: Some(root.to_string_lossy().into_owned()),
            base_ref: Some("HEAD~1".to_string()),
            ..McpTaskParams::default()
        }))
        .await
        .expect("context_task");

    assert_eq!(stdout(&cli), format!("{mcp}\n"));
    assert!(
        mcp.contains("generated file(s) changed, not listed"),
        "{mcp}"
    );
    assert!(mcp.contains("`src/api/mod.rs`"), "{mcp}");
    assert!(!mcp.contains(".context-init/knowledge/"), "{mcp}");
}

#[test]
fn cli_workspace_lists_child_repos() {
    let sb = Sandbox::new("ws_cli");
    for name in ["a-svc", "b-svc"] {
        let repo = sb.project().join(name);
        fs::create_dir_all(&repo).unwrap();
        let out = Command::new("git")
            .args(["init", "-q"])
            .current_dir(&repo)
            .output()
            .unwrap();
        assert!(out.status.success());
    }
    let out = sb.run(&["workspace", "."]);
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    assert!(
        stdout(&out).contains("a-svc") && stdout(&out).contains("b-svc"),
        "{}",
        stdout(&out)
    );
}

#[test]
fn cli_search_ranks_by_symbol_and_honors_top_k() {
    let sb = Sandbox::new("search_cli");
    sb.write_fixture();
    assert!(sb.run(&["init", ".", "--compact"]).status.success());
    let out = sb.run(&["search", "run_engine", ".", "--top-k", "1"]);
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("engine"), "{text}");
    assert_eq!(text.matches("### `").count(), 1, "{text}");
}

#[test]
fn cli_search_follows_next_cursor_across_pages() {
    let sb = Sandbox::new("search_cursor");
    sb.write_fixture();
    assert!(sb.run(&["init", ".", "--compact"]).status.success());
    fs::write(
        sb.project().join(".context-init.toml"),
        "max_response_tokens = 70\n",
    )
    .unwrap();
    let first = stdout(&sb.run(&["search", "run", "."]));
    let cursor = first
        .split("next_cursor: \"")
        .nth(1)
        .and_then(|t| t.split('"').next())
        .filter(|c| !c.is_empty())
        .unwrap_or_else(|| panic!("no next_cursor in: {first}"))
        .to_string();
    let second = sb.run(&["search", "run", ".", "--cursor", &cursor]);
    assert!(second.status.success(), "{}", stderr(&second));
    assert_ne!(stdout(&second), first);
}

#[test]
fn cli_setup_all_keeps_the_original_of_a_shared_rules_file() {
    let sb = Sandbox::new("setup_shared_rules");
    let gemini = sb.home().join(".gemini");
    fs::create_dir_all(gemini.join("config")).unwrap();
    fs::write(gemini.join("GEMINI.md"), "ORIGINAL RULES\n").unwrap();
    let out = sb.run(&["setup", "all", "--write"]);
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    let backups: Vec<String> = fs::read_dir(&gemini)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("GEMINI.md.bak"))
        .map(|e| fs::read_to_string(e.path()).unwrap())
        .collect();
    assert!(
        !backups.is_empty() && backups.iter().all(|b| b == "ORIGINAL RULES\n"),
        "{backups:?}"
    );
}

// --- CLI operational telemetry (Task 4) ---

impl Sandbox {
    /// Runs the binary with `CLAUDECODE` explicitly set or cleared, independent of the host env.
    fn run_with_claudecode(&self, args: &[&str], claudecode: bool) -> Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_context-init"));
        cmd.args(args)
            .current_dir(self.project())
            .env("HOME", self.home())
            .env("XDG_CONFIG_HOME", self.home().join(".config"))
            .env("XDG_DATA_HOME", self.data_home())
            .env("XDG_CACHE_HOME", self.home().join(".cache"))
            .env("NO_COLOR", "1");
        if claudecode {
            cmd.env("CLAUDECODE", "1");
        } else {
            cmd.env_remove("CLAUDECODE");
        }
        for (k, _) in std::env::vars() {
            if k.starts_with("CONTEXT_INIT_") {
                cmd.env_remove(k);
            }
        }
        cmd.output().expect("run context-init")
    }

    fn set_telemetry(&self, enabled: bool) {
        let dir = self.home().join(".config/context-init");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("config.toml"),
            format!("[telemetry]\nenabled = {enabled}\n"),
        )
        .unwrap();
    }

    fn recorded_events(&self) -> Vec<ci_core::telemetry::TelemetryEvent> {
        ci_core::telemetry::JsonlTelemetrySink::new(self.data_home(), true)
            .read_all_events()
            .unwrap()
    }

    fn operational(&self, tool: &str) -> Vec<ci_core::telemetry::OperationalSignal> {
        use ci_core::telemetry::TelemetrySignal;
        self.recorded_events()
            .into_iter()
            .filter_map(|e| match e.signal {
                TelemetrySignal::Operational(op) if op.tool == tool => Some(op),
                _ => None,
            })
            .collect()
    }

    fn efficiency(&self, tool: &str) -> Vec<ci_core::telemetry::EfficiencySignal> {
        use ci_core::telemetry::TelemetrySignal;
        self.recorded_events()
            .into_iter()
            .filter_map(|e| match e.signal {
                TelemetrySignal::Efficiency(ef) if ef.tool == tool => Some(ef),
                _ => None,
            })
            .collect()
    }

    /// Fixture project initialized with telemetry off, then telemetry switched on.
    fn initialized_with_telemetry(&self) {
        self.write_fixture();
        self.set_telemetry(false);
        let init = self.run_with_claudecode(&["init", "."], false);
        assert!(init.status.success(), "{}", stderr(&init));
        self.set_telemetry(true);
    }
}

#[test]
fn cli_records_claude_harness() {
    let sb = Sandbox::new("tel_claude");
    sb.initialized_with_telemetry();
    let out = sb.run_with_claudecode(&["check", "--compact"], true);
    assert!(out.status.success(), "{}", stderr(&out));
    let ops = sb.operational("check");
    assert_eq!(ops.len(), 1, "{ops:?}");
    assert_eq!(ops[0].channel, "cli");
    assert_eq!(ops[0].harness.as_deref(), Some("claude-code"));
    assert!(ops[0].nested);
    assert!(ops[0].success);
}

#[test]
fn cli_without_markers_is_terminal() {
    let sb = Sandbox::new("tel_terminal");
    sb.initialized_with_telemetry();
    let out = sb.run_with_claudecode(&["check", "--compact"], false);
    assert!(out.status.success(), "{}", stderr(&out));
    let ops = sb.operational("check");
    assert_eq!(ops.len(), 1, "{ops:?}");
    assert_eq!(ops[0].harness.as_deref(), Some("terminal"));
    assert!(!ops[0].nested);
}

#[test]
fn cli_mcp_subcommand_not_instrumented() {
    let sb = Sandbox::new("tel_not_instrumented");
    sb.initialized_with_telemetry();
    let out = sb.run_with_claudecode(&["telemetry", "report"], false);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(sb.recorded_events().is_empty());
}

#[test]
fn cli_telemetry_disabled_records_nothing() {
    let sb = Sandbox::new("tel_disabled");
    sb.initialized_with_telemetry();
    sb.set_telemetry(false);
    let out = sb.run_with_claudecode(&["check", "--compact"], true);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(!sb.data_home().join("context-init/telemetry").exists());
}

#[test]
fn cli_failed_command_records_error_and_keeps_exit_code() {
    let sb = Sandbox::new("tel_error");
    sb.initialized_with_telemetry();
    let out = sb.run_with_claudecode(&["pack", "no-such-subsystem"], false);
    assert!(!out.status.success());
    let ops = sb.operational("pack");
    assert_eq!(ops.len(), 1, "{ops:?}");
    assert!(!ops[0].success);
    assert!(ops[0].error_class.is_some());
}

#[test]
fn cli_nonzero_exit_without_error_is_ok_outcome() {
    let sb = Sandbox::new("tel_exit_code");
    sb.initialized_with_telemetry();
    fs::create_dir_all(sb.project().join("src/newmod")).unwrap();
    fs::write(sb.project().join("src/newmod/mod.rs"), "pub fn x() {}\n").unwrap();
    let out = sb.run_with_claudecode(&["check", "--exit-code", "--compact"], false);
    assert_eq!(
        out.status.code(),
        Some(1),
        "{}{}",
        stdout(&out),
        stderr(&out)
    );
    let ops = sb.operational("check");
    assert_eq!(ops.len(), 1, "{ops:?}");
    assert!(ops[0].success);
}

#[test]
fn cli_pack_records_efficiency() {
    let sb = Sandbox::new("tel_eff_pack");
    sb.initialized_with_telemetry();
    let out = sb.run_with_claudecode(&["pack", "all"], false);
    assert!(out.status.success(), "{}", stderr(&out));
    let effs = sb.efficiency("context_pack");
    assert_eq!(effs.len(), 1, "{effs:?}");
    assert!(effs[0].source_tokens > 0);
    assert!(effs[0].response_tokens > 0);
}

#[test]
fn cli_search_records_efficiency() {
    let sb = Sandbox::new("tel_eff_search");
    sb.initialized_with_telemetry();
    let out = sb.run_with_claudecode(&["search", "zzqxnomatchtoken"], false);
    assert!(out.status.success(), "{}", stderr(&out));
    let effs = sb.efficiency("context_search");
    assert_eq!(effs.len(), 1, "{effs:?}");
    assert!(effs[0].empty_search);
}

#[test]
fn cli_task_records_efficiency() {
    let sb = Sandbox::new("tel_eff_task");
    sb.initialized_with_telemetry();
    let out = sb.run_with_claudecode(&["task", "--paths", "src/api/mod.rs"], false);
    assert!(out.status.success(), "{}", stderr(&out));
    let effs = sb.efficiency("context_task");
    assert_eq!(effs.len(), 1, "{}{effs:?}", stdout(&out));
    assert!(effs[0].source_tokens > 0);
    assert!(effs[0].response_tokens > 0);
}

/// A linked worktree follows its own checkout, like a clone: a subsystem whose sources are
/// not in the worktree's commit is pruned there, whatever the main checkout holds.
#[test]
fn cli_update_prune_in_a_worktree_follows_its_own_checkout() {
    let sb = Sandbox::new("prune_worktree");
    let main = sb.project();
    sb.write_fixture();
    fs::write(main.join(".context-init.toml"), "touch_agents_md = true\n").unwrap();
    sb.git_in(&main, &["init", "-q"]);
    sb.git_in(&main, &["add", "."]);
    sb.git_in(&main, &["commit", "-q", "-m", "source"]);
    sb.git_in(&main, &["branch", "before-local"]);

    fs::create_dir_all(main.join("src/local")).unwrap();
    fs::write(main.join("src/local/mod.rs"), "pub fn local() {}\n").unwrap();
    sb.git_in(&main, &["add", "."]);
    let init = sb.run_in(&main, &["init", "--compact"]);
    assert!(init.status.success(), "{}", stderr(&init));
    sb.git_in(&main, &["add", "-A"]);
    sb.git_in(&main, &["commit", "-q", "-m", "local + knowledge"]);
    let index_of = |dir: &Path| {
        ci_core::storage::L0Index::load_from_file(
            &dir.join(".context-init/knowledge/L0_index.json"),
        )
        .unwrap()
    };
    let has_local = |dir: &Path| {
        index_of(dir)
            .subsystems
            .iter()
            .any(|s| s.files.iter().any(|f| f.path == "src/local/mod.rs"))
    };
    assert!(has_local(&main));

    // The worktree is cut from the commit that has the sources but not the knowledge base of
    // `main`; its own base is made by `init` there, then the sources are removed in it.
    let wt = sb.dir.join("linked");
    sb.git_in(
        &main,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "linked",
            wt.to_str().unwrap(),
        ],
    );
    sb.git_in(&wt, &["rm", "-q", "-r", "src/local"]);
    assert!(has_local(&wt));
    let update = sb.run_in(&wt, &["update", "--prune", "--compact"]);
    assert!(update.status.success(), "{}", stderr(&update));
    assert!(!has_local(&wt), "{}", stdout(&update));
    assert!(
        stdout(&update).contains("no longer detected"),
        "{}",
        stdout(&update)
    );
    assert!(has_local(&main), "the main checkout is not touched");
    let again = sb.run_in(&wt, &["check", "--exit-code", "--compact"]);
    assert!(again.status.success(), "{}", stdout(&again));
}

#[test]
fn cli_update_prune_removes_regrouped_card_with_sources_in_both_checkouts() {
    let sb = Sandbox::new("prune_regrouped");
    let main = sb.project();
    sb.write_fixture();
    sb.git_in(&main, &["init", "-q"]);
    sb.git_in(&main, &["add", "."]);
    sb.git_in(&main, &["commit", "-q", "-m", "source"]);
    let init = sb.run(&["init", "--compact"]);
    assert!(init.status.success(), "{}", stderr(&init));
    sb.git_in(&main, &["add", ".context-init", "AGENTS.md"]);
    sb.git_in(&main, &["commit", "-q", "-m", "knowledge"]);
    let wt = sb.dir.join("linked");
    sb.git_in(
        &main,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "linked",
            wt.to_str().unwrap(),
        ],
    );

    let knowledge = wt.join(".context-init/knowledge");
    let index_path = knowledge.join("L0_index.json");
    let mut index = ci_core::storage::L0Index::load_from_file(&index_path).unwrap();
    // An old grouping can refer to files that the detector now assigns elsewhere.
    let mut old = index
        .subsystems
        .iter()
        .find(|s| !s.files.is_empty())
        .unwrap()
        .clone();
    let current_id = old.id.clone();
    let current_card = knowledge.join(&old.l1_path);
    old.id = "old_group".into();
    old.l1_path = "subsystems/old_group.md".into();
    let old_card = knowledge.join(&old.l1_path);
    fs::copy(&current_card, &old_card).unwrap();
    index.subsystems.push(old);
    fs::write(&index_path, serde_json::to_string_pretty(&index).unwrap()).unwrap();

    let update = sb.run_in(&wt, &["update", "--prune"]);
    assert!(update.status.success(), "{}", stderr(&update));
    assert!(!old_card.exists());
    assert!(current_card.is_file());
    let output = stdout(&update);
    assert!(
        output.contains("no longer detected: [old_group]"),
        "{output}"
    );
    let index = ci_core::storage::L0Index::load_from_file(&index_path).unwrap();
    assert!(!index.subsystems.iter().any(|s| s.id == "old_group"));
    assert!(index.subsystems.iter().any(|s| s.id == current_id));
}

#[test]
fn cli_update_prune_cleans_missing_subsystems() {
    let sb = Sandbox::new("cli_prune");
    let proj = sb.project();
    let src_a = proj.join("crates/alpha/src");
    let src_b = proj.join("crates/beta/src");
    fs::create_dir_all(&src_a).unwrap();
    fs::create_dir_all(&src_b).unwrap();
    fs::write(
        proj.join("Cargo.toml"),
        "[workspace]\nmembers = [\"crates/alpha\", \"crates/beta\"]\n",
    )
    .unwrap();
    fs::write(
        proj.join("crates/alpha/Cargo.toml"),
        "[package]\nname = \"alpha\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::write(src_a.join("lib.rs"), "pub fn a() {}\n").unwrap();
    fs::write(
        proj.join("crates/beta/Cargo.toml"),
        "[package]\nname = \"beta\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::write(src_b.join("lib.rs"), "pub fn b() {}\n").unwrap();

    let out = sb.run(&["init", "--compact"]);
    assert!(out.status.success(), "init failed: {}", stderr(&out));

    let card_b = proj.join(".context-init/knowledge/subsystems/crates_beta.md");
    assert!(card_b.is_file());

    // Remove beta module
    fs::remove_dir_all(proj.join("crates/beta")).unwrap();
    fs::write(
        proj.join("Cargo.toml"),
        "[workspace]\nmembers = [\"crates/alpha\"]\n",
    )
    .unwrap();

    // Check reports drift with prune hint
    let check_out = sb.run(&["check", "--compact"]);
    let check_str = stdout(&check_out);
    assert!(
        check_str.contains("missing=[crates_beta]"),
        "check: {check_str}"
    );
    assert!(
        check_str.contains("update --prune"),
        "prune hint: {check_str}"
    );

    // Run update --prune
    let update_out = sb.run(&["update", "--prune", "--compact"]);
    assert!(
        update_out.status.success(),
        "update failed: {}",
        stderr(&update_out)
    );
    let update_str = stdout(&update_out);
    assert!(
        update_str.contains("1 pruned"),
        "update output: {update_str}"
    );
    assert!(!card_b.exists(), "card file must be deleted");

    // Check now reports OK: 0 drift
    let clean_check = sb.run(&["check", "--compact", "--exit-code"]);
    assert!(
        clean_check.status.success(),
        "clean check failed: {}{}",
        stdout(&clean_check),
        stderr(&clean_check)
    );
    assert!(
        stdout(&clean_check).contains("OK"),
        "check ok: {}",
        stdout(&clean_check)
    );
}

#[test]
fn cli_check_reports_legacy_agents_knowledge_hint() {
    let sb = Sandbox::new("cli_legacy_hint");
    let proj = sb.project();
    let legacy = proj.join(".agents/knowledge");
    fs::create_dir_all(&legacy).unwrap();
    fs::write(legacy.join("L0_index.json"), "{}\n").unwrap();

    let out = sb.run(&["check"]);
    let text = format!("{}{}", stdout(&out), stderr(&out));
    assert!(
        text.contains("Legacy knowledge base found at"),
        "output: {text}"
    );
    assert!(
        text.replace('\\', "/").contains(".agents/knowledge"),
        "output: {text}"
    );
}

#[cfg(unix)]
#[test]
fn cli_pack_repomix_is_ignored_under_output_budget() {
    let sb = Sandbox::new("pack_repomix_budget");
    write_budget_fixture(&sb);
    assert!(sb.run(&["init", ".", "--compact"]).status.success());
    let bin = sb.dir.join("repomix-bin");
    fs::create_dir_all(&bin).unwrap();
    let marker = sb.dir.join("repomix.called");
    let script = bin.join("repomix");
    fs::write(
        &script,
        format!("#!/bin/sh\ntouch '{}'\nexit 0\n", marker.display()),
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let out = sb.run_with_path(
        &[
            "pack",
            "all",
            ".",
            "--repomix",
            "--no-compress",
            "--max-lines",
            "25",
        ],
        &path,
    );
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    assert!(!marker.exists(), "repomix ran despite the budget");
    assert!(
        stderr(&out).contains("--repomix ignored"),
        "{}",
        stderr(&out)
    );
    let text = stdout(&out);
    assert!(text.lines().count() <= 25, "{text}");
    assert!(text.contains("--cursor \"cur_"), "{text}");

    // Without a budget the fake repomix is used.
    let out = sb.run_with_path(&["pack", "all", ".", "--repomix"], &path);
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    assert!(marker.exists(), "repomix should run without a budget");
}

#[test]
fn cli_edit_update_commit_update_is_idempotent_and_check_is_fresh() {
    let sb = Sandbox::new("cli_idempotent_cycle");
    sb.write_fixture();
    let proj = sb.project();
    fs::write(
        proj.join("mise.toml"),
        "[tasks.zeta]\nrun = \"echo z\"\n[tasks.alpha]\nrun = \"echo a\"\n[tasks.mid]\nrun = \"echo m\"\n[tasks.beta]\nrun = \"echo b\"\n",
    )
    .unwrap();
    sb.git_in(&proj, &["init", "-q"]);
    sb.git_in(&proj, &["add", "-A"]);
    sb.git_in(&proj, &["commit", "-q", "-m", "init"]);

    let init_out = sb.run(&["init", ".", "--compact"]);
    assert!(
        init_out.status.success(),
        "init failed: {}{}",
        stdout(&init_out),
        stderr(&init_out)
    );
    sb.git_in(&proj, &["add", "-A"]);
    sb.git_in(&proj, &["commit", "-q", "-m", "kb init"]);

    // 1. Edit existing source, run update (dirty), verify pre-commit `check --exit-code` passes.
    fs::write(
        proj.join("src/api/mod.rs"),
        "pub struct Thing;\npub fn run_api() -> u32 {\n    42\n}\n",
    )
    .unwrap();
    let upd1 = sb.run(&["update", ".", "--compact"]);
    assert!(
        upd1.status.success(),
        "update 1 failed: {}{}",
        stdout(&upd1),
        stderr(&upd1)
    );
    let chk_pre = sb.run(&["check", ".", "--exit-code", "--compact"]);
    assert!(
        chk_pre.status.success(),
        "pre-commit check failed: {}{}",
        stdout(&chk_pre),
        stderr(&chk_pre)
    );

    // 2. Commit everything together, run update again -> working tree remains clean and check passes.
    sb.git_in(&proj, &["add", "-A"]);
    sb.git_in(&proj, &["commit", "-q", "-m", "edit api + kb"]);
    let upd2 = sb.run(&["update", ".", "--compact"]);
    assert!(
        upd2.status.success(),
        "update 2 failed: {}{}",
        stdout(&upd2),
        stderr(&upd2)
    );
    assert_eq!(sb.git_in(&proj, &["status", "--porcelain"]).trim(), "");
    let chk_post = sb.run(&["check", ".", "--exit-code", "--compact"]);
    assert!(
        chk_post.status.success(),
        "post-commit check failed: {}{}",
        stdout(&chk_post),
        stderr(&chk_post)
    );

    // 3. Add untracked directory + file, update, commit all, update -> still clean and fresh.
    fs::create_dir_all(proj.join("src/new_mod")).unwrap();
    fs::write(
        proj.join("src/new_mod/mod.rs"),
        "pub fn run_new_mod() -> u32 {\n    7\n}\n",
    )
    .unwrap();
    fs::write(
        proj.join("src/main.rs"),
        "mod api;\nmod engine;\nmod new_mod;\nmod store;\nfn main() {}\n",
    )
    .unwrap();
    // An agent's own new files are staged first: files Git does not know are not indexed.
    sb.git_in(&proj, &["add", "src/new_mod", "src/main.rs"]);
    let upd3 = sb.run(&["update", ".", "--compact"]);
    assert!(
        upd3.status.success(),
        "update 3 failed: {}{}",
        stdout(&upd3),
        stderr(&upd3)
    );
    sb.git_in(&proj, &["add", "-A"]);
    sb.git_in(&proj, &["commit", "-q", "-m", "add new_mod + kb"]);
    let upd4 = sb.run(&["update", ".", "--compact"]);
    assert!(
        upd4.status.success(),
        "update 4 failed: {}{}",
        stdout(&upd4),
        stderr(&upd4)
    );
    assert_eq!(sb.git_in(&proj, &["status", "--porcelain"]).trim(), "");
    let chk_new_mod = sb.run(&["check", ".", "--exit-code", "--compact"]);
    assert!(
        chk_new_mod.status.success(),
        "new_mod post-commit check failed: {}{}",
        stdout(&chk_new_mod),
        stderr(&chk_new_mod)
    );

    // 4. Subsequent source edit makes `check --exit-code` fail until `update` refreshes the card.
    fs::write(
        proj.join("src/api/mod.rs"),
        "pub struct Thing;\npub fn run_api() -> u32 {\n    99\n}\npub fn run_api_v2() {}\n",
    )
    .unwrap();
    let chk_stale = sb.run(&["check", ".", "--exit-code", "--compact"]);
    assert!(
        !chk_stale.status.success(),
        "expected stale check failure: {}{}",
        stdout(&chk_stale),
        stderr(&chk_stale)
    );
    let upd5 = sb.run(&["update", ".", "--compact"]);
    assert!(
        upd5.status.success(),
        "update 5 failed: {}{}",
        stdout(&upd5),
        stderr(&upd5)
    );
    let chk_refreshed = sb.run(&["check", ".", "--exit-code", "--compact"]);
    assert!(
        chk_refreshed.status.success(),
        "refreshed check failed: {}{}",
        stdout(&chk_refreshed),
        stderr(&chk_refreshed)
    );
}

#[test]
fn cli_check_compact_lists_git_stale_ids() {
    let sb = Sandbox::new("check_git_stale");
    sb.write_fixture();
    sb.git_in(&sb.project(), &["init", "-q"]);
    sb.git_in(&sb.project(), &["add", "-A"]);
    sb.git_in(&sb.project(), &["commit", "-q", "-m", "base"]);
    assert!(sb.run(&["init", ".", "--compact"]).status.success());
    sb.git_in(&sb.project(), &["add", "-A"]);
    sb.git_in(&sb.project(), &["commit", "-q", "-m", "kb"]);

    fs::write(
        sb.project().join("src/api/mod.rs"),
        "pub fn run_api() -> u32 {\n    2\n}\n",
    )
    .unwrap();
    sb.git_in(&sb.project(), &["commit", "-q", "-am", "change api"]);

    let out = sb.run(&["check", ".", "--compact", "--exit-code"]);
    assert_eq!(out.status.code(), Some(1), "{}", stdout(&out));
    let line = stdout(&out);
    assert!(line.contains("git_stale=[src_api]"), "{line}");
}

#[test]
fn cli_update_preserves_agents_md_when_touch_agents_md_is_false() {
    let sb = Sandbox::new("update_touch_agents_false");
    sb.write_fixture();
    fs::write(
        sb.project().join(".context-init.toml"),
        "touch_agents_md = false\n",
    )
    .unwrap();
    let agents_path = sb.project().join("AGENTS.md");
    let custom_agents = "# Project Rules\n\nKeep me byte-for-byte identical.\n";
    fs::write(&agents_path, custom_agents).unwrap();

    let init = sb.run(&["init", ".", "--no-agents-md", "--compact"]);
    assert!(init.status.success(), "{}", stderr(&init));
    assert_eq!(fs::read(&agents_path).unwrap(), custom_agents.as_bytes());

    // Structural change with explicit `touch_agents_md = false`: KB updates, AGENTS.md does not.
    fs::create_dir_all(sb.project().join("src/extra")).unwrap();
    fs::write(sb.project().join("src/extra/mod.rs"), "pub fn hi() {}\n").unwrap();
    fs::write(
        sb.project().join("src/main.rs"),
        "mod api;\nmod engine;\nmod extra;\nmod store;\nfn main() {}\n",
    )
    .unwrap();
    let upd = sb.run(&["update", ".", "--compact"]);
    assert!(upd.status.success(), "{}{}", stdout(&upd), stderr(&upd));
    let index = ci_core::storage::L0Index::load_from_file(&kb_index(&sb)).unwrap();
    assert!(index.subsystems.iter().any(|s| s.id == "src_extra"));
    assert_eq!(fs::read(&agents_path).unwrap(), custom_agents.as_bytes());

    // Default config (`touch_agents_md` omitted, defaults to false) also leaves AGENTS.md untouched.
    fs::remove_file(sb.project().join(".context-init.toml")).unwrap();
    fs::create_dir_all(sb.project().join("src/extra2")).unwrap();
    fs::write(sb.project().join("src/extra2/mod.rs"), "pub fn hi2() {}\n").unwrap();
    fs::write(
        sb.project().join("src/main.rs"),
        "mod api;\nmod engine;\nmod extra;\nmod extra2;\nmod store;\nfn main() {}\n",
    )
    .unwrap();
    let upd_default = sb.run(&["update", ".", "--compact"]);
    assert!(
        upd_default.status.success(),
        "{}{}",
        stdout(&upd_default),
        stderr(&upd_default)
    );
    let index = ci_core::storage::L0Index::load_from_file(&kb_index(&sb)).unwrap();
    assert!(index.subsystems.iter().any(|s| s.id == "src_extra2"));
    assert_eq!(fs::read(&agents_path).unwrap(), custom_agents.as_bytes());

    // `--prune` with default `touch_agents_md = false` removes the card/index entry, not AGENTS.md.
    fs::remove_dir_all(sb.project().join("src/extra2")).unwrap();
    fs::write(
        sb.project().join("src/main.rs"),
        "mod api;\nmod engine;\nmod extra;\nmod store;\nfn main() {}\n",
    )
    .unwrap();
    let upd_prune = sb.run(&["update", ".", "--prune", "--compact"]);
    assert!(
        upd_prune.status.success(),
        "{}{}",
        stdout(&upd_prune),
        stderr(&upd_prune)
    );
    let index = ci_core::storage::L0Index::load_from_file(&kb_index(&sb)).unwrap();
    assert!(!index.subsystems.iter().any(|s| s.id == "src_extra2"));
    assert_eq!(fs::read(&agents_path).unwrap(), custom_agents.as_bytes());
}

#[test]
fn cli_update_updates_agents_md_when_touch_agents_md_is_true_unless_no_agents_md() {
    let sb = Sandbox::new("update_touch_agents_true");
    sb.write_fixture();
    fs::write(
        sb.project().join(".context-init.toml"),
        "touch_agents_md = true\n",
    )
    .unwrap();
    let agents_path = sb.project().join("AGENTS.md");
    let custom_agents = "# Project Rules\n\nInitial content.\n";
    fs::write(&agents_path, custom_agents).unwrap();

    let init = sb.run(&["init", ".", "--no-agents-md", "--compact"]);
    assert!(init.status.success(), "{}", stderr(&init));

    fs::create_dir_all(sb.project().join("src/extra")).unwrap();
    fs::write(sb.project().join("src/extra/mod.rs"), "pub fn hi() {}\n").unwrap();
    fs::write(
        sb.project().join("src/main.rs"),
        "mod api;\nmod engine;\nmod extra;\nmod store;\nfn main() {}\n",
    )
    .unwrap();

    // `--no-agents-md` still suppresses AGENTS.md updates even when `touch_agents_md = true`.
    let upd_suppressed = sb.run(&["update", ".", "--no-agents-md", "--compact"]);
    assert!(
        upd_suppressed.status.success(),
        "{}{}",
        stdout(&upd_suppressed),
        stderr(&upd_suppressed)
    );
    assert_eq!(fs::read(&agents_path).unwrap(), custom_agents.as_bytes());

    // Without `--no-agents-md`, `touch_agents_md = true` updates AGENTS.md.
    let upd = sb.run(&["update", ".", "--compact"]);
    assert!(upd.status.success(), "{}{}", stdout(&upd), stderr(&upd));
    let after = fs::read_to_string(&agents_path).unwrap();
    assert!(after.contains("context_get_subsystems"), "{after}");
    assert!(after.contains("# Project Rules"), "{after}");
}

/// Both init and update must say which subsystems a failing model left undescribed.
#[test]
fn cli_failing_model_names_subsystems_left_without_description() {
    let sb = Sandbox::new("left_without");
    sb.write_fixture();
    fs::write(
        sb.project().join(".context-init.toml"),
        "[models.bad]\nkind = \"command\"\ncommand = [\"false\"]\n\n[roles]\ninit = [\"bad\"]\nupdate = [\"bad\"]\n",
    )
    .unwrap();
    let git = |args: &[&str]| sb.git_in(&sb.project(), args);
    git(&["init", "-q"]);
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "source"]);

    let init = sb.run(&["init", "."]);
    assert!(init.status.success(), "{}", stderr(&init));
    let err = stderr(&init);
    assert!(err.contains("(error): "), "{err}");
    for id in ["api", "engine", "store"] {
        assert!(err.contains(id), "{id} not in {err}");
    }

    fs::create_dir_all(sb.project().join("src/extra")).unwrap();
    fs::write(sb.project().join("src/extra/mod.rs"), "pub fn extra() {}\n").unwrap();
    git(&["add", "."]);
    let update = sb.run(&["update", "."]);
    assert!(update.status.success(), "{}", stderr(&update));
    let err = stderr(&update);
    assert!(err.contains("(error): ") && err.contains("extra"), "{err}");
}

/// Files placed directly in root `src/` next to subdirectories are part of the base.
#[test]
fn cli_root_src_files_are_packed_and_checked() {
    let sb = Sandbox::new("root_src");
    sb.write_fixture();
    let git = |args: &[&str]| sb.git_in(&sb.project(), args);
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "source"]);
    let init = sb.run(&["--role", "init=none", "init", ".", "--compact"]);
    assert!(init.status.success(), "{}{}", stdout(&init), stderr(&init));
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "kb"]);

    let toc = sb.run(&["pack", "src", ".", "--toc"]);
    assert!(toc.status.success(), "{}{}", stdout(&toc), stderr(&toc));
    let out = stdout(&toc);
    assert!(out.contains("src/main.rs") && out.contains("main"), "{out}");
    assert!(!out.contains("src/api/"), "{out}");

    let check = |ok: bool| {
        let out = sb.run(&["check", ".", "--exit-code"]);
        let all = format!("{}{}", stdout(&out), stderr(&out));
        assert_eq!(out.status.success(), ok, "{all}");
        all
    };
    check(true);

    let main_rs = sb.project().join("src/main.rs");
    let mut text = fs::read_to_string(&main_rs).unwrap();
    text.push_str("pub struct Added;\npub fn added_fn() {}\n");
    fs::write(&main_rs, text).unwrap();
    let report = check(false);
    assert!(
        report
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .any(|w| w == "src"),
        "{report}"
    );

    let update = sb.run(&["update", ".", "--prune", "--compact"]);
    assert!(update.status.success(), "{}", stderr(&update));
    check(true);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "change"]);
    let again = sb.run(&["update", ".", "--prune", "--compact"]);
    assert!(again.status.success(), "{}", stderr(&again));
    assert_eq!(git(&["status", "--porcelain", "--", ".context-init"]), "");
}

/// A project with calls, a test, a TypeScript file and no knowledge base.
fn graph_project(tag: &str) -> Sandbox {
    let sb = Sandbox::new(tag);
    let root = sb.project();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("Cargo.toml"), "[package]\nname = \"g\"\n").unwrap();
    let mut lib =
        "pub fn leaf() {}\nfn mid() {\n    leaf();\n}\nfn top() {\n    mid();\n}\n".to_string();
    for i in 0..60 {
        lib += &format!("fn caller_number_{i}() {{\n    top();\n}}\n");
    }
    fs::write(root.join("src/lib.rs"), lib).unwrap();
    fs::write(root.join("src/view.ts"), "export function view() {}\n").unwrap();
    sb.git_in(&root, &["init", "-q"]);
    sb.git_in(&root, &["add", "."]);
    sb.git_in(&root, &["commit", "-qm", "init"]);
    sb
}

#[test]
fn cli_graph_modes_without_knowledge_base() {
    let sb = graph_project("graph");
    for (mode, expected) in [
        (
            "callers",
            "callers: 1 function, 1 call\nsrc/lib.rs\n  mid 3\n",
        ),
        ("callees", "callees: 0 functions"),
        (
            "impact",
            "impact (depth 2): 2 functions\nsrc/lib.rs\n  mid 3\ndepth 2\nsrc/lib.rs\n  top 6 -> mid\n",
        ),
    ] {
        let args = ["graph", "leaf", "--mode", mode];
        let (first, second) = (sb.run(&args), sb.run(&args));
        assert!(first.status.success(), "{}", stderr(&first));
        assert_eq!(first.stdout, second.stdout);
        let text = stdout(&first);
        if mode == "callees" {
            assert!(
                text.contains("no callees found in 1 Rust file\n"),
                "{expected}: {text}"
            );
        } else {
            assert!(text.contains(expected), "{text}");
        }
    }
    assert_eq!(sb.git_in(&sb.project(), &["status", "--porcelain"]), "");
    let missing = sb.run(&["graph", "view"]);
    assert!(
        stdout(&missing).contains("not read: 1 .ts"),
        "{}",
        stdout(&missing)
    );
    let ts = sb.run(&["graph", "view", "--file", "src/view.ts"]);
    assert!(
        stdout(&ts).contains("not built for .ts files"),
        "{}",
        stdout(&ts)
    );
}

#[test]
fn cli_graph_pages_and_checks_arguments() {
    let sb = graph_project("graph_pages");
    fs::write(
        sb.project().join(".context-init.toml"),
        "max_response_tokens = 128\n",
    )
    .unwrap();
    let first = stdout(&sb.run(&["graph", "top"]));
    let cursor = first.split("next_cursor: \"").nth(1).expect(&first);
    let cursor = cursor.split('"').next().unwrap();
    let next = sb.run(&["graph", "top", "--cursor", cursor]);
    assert!(next.status.success(), "{}", stderr(&next));
    assert!(
        stdout(&next).contains("caller_number_"),
        "{}",
        stdout(&next)
    );
    assert_ne!(stdout(&next), first);
    for args in [
        ["graph", "top", "--cursor", "junk"],
        ["graph", "mid", "--cursor", cursor],
        ["graph", "top", "--file", "../lib.rs"],
        ["graph", "top", "--file", "/etc/hosts"],
        ["graph", "top", "--depth", "0"],
        ["graph", "top", "--depth", "6"],
    ] {
        assert!(!sb.run(&args).status.success(), "{args:?}");
    }
    #[cfg(unix)]
    {
        let outside = sb.dir.join("outside.rs");
        fs::write(&outside, "fn top() {}\n").unwrap();
        std::os::unix::fs::symlink(&outside, sb.project().join("src/out.rs")).unwrap();
        let out = sb.run(&["graph", "top", "--file", "src/out.rs"]);
        assert!(!out.status.success(), "{}", stdout(&out));
    }
    // The full footer names an option of this command.
    let config = sb.project().join(".context-init.toml");
    fs::write(config, "max_response_tokens = 300\n").unwrap();
    let page = stdout(&sb.run(&["graph", "top"]));
    assert!(page.contains("or --file to narrow"), "{page}");
    let help = stdout(&sb.run(&["graph", "--help"]));
    assert!(help.contains("macro_rules! bodies"), "{help}");
}

#[test]
fn cli_graph_refuses_a_file_and_says_when_it_searched_a_part() {
    let sb = graph_project("graph_part");
    let file = sb.run(&["graph", "leaf", "src/lib.rs"]);
    assert!(!file.status.success(), "{}", stdout(&file));
    assert!(
        stderr(&file).contains("is a file, not a project directory"),
        "{}",
        stderr(&file)
    );
    let part = "searched only src, not the whole repository";
    let below = stdout(&sb.run(&["graph", "leaf", "src"]));
    assert!(below.trim_end().ends_with(part), "{below}");
    let whole = stdout(&sb.run(&["graph", "leaf"]));
    assert!(!whole.contains("searched only"), "{whole}");
    fs::remove_dir_all(sb.project().join(".git")).unwrap();
    let plain = stdout(&sb.run(&["graph", "leaf", "src"]));
    assert!(!plain.contains("searched only"), "{plain}");
}

#[test]
fn cli_subsystems_lists_every_subsystem() {
    let sb = Sandbox::new("cli_subsystems");
    sb.write_fixture();

    let out = sb.run(&["subsystems"]);
    assert!(!out.status.success(), "{}", stdout(&out));
    let search = sb.run(&["search", "api"]);
    assert_eq!(out.status.code(), search.status.code());
    assert_eq!(stderr(&out), stderr(&search));

    assert!(sb.run(&["init", ".", "--compact"]).status.success());
    let out = sb.run(&["subsystems"]);
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    let text = stdout(&out);
    let line = text
        .lines()
        .find(|l| l.starts_with("src_api ("))
        .unwrap_or_else(|| panic!("{text}"));
    assert!(line.starts_with("src_api (1 files, "), "{line}");
    assert!(line.contains(" tokens): "), "{line}");

    let out = sb.run(&["subsystems", ".", "--compact"]);
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    let json = stdout(&out);
    assert_eq!(json.trim_end().lines().count(), 1, "{json}");
    let v: serde_json::Value = serde_json::from_str(&json).expect("json array");
    let entries = v.as_array().expect("array");
    assert_eq!(entries.len(), text.lines().count());
    for field in ["id", "name", "summary", "file_count", "tokens"] {
        assert!(entries[0].get(field).is_some(), "{field}: {v}");
    }
}

#[test]
fn cli_mcp_require_path_conflicts_with_a_default_root() {
    let sb = Sandbox::new("cli_require_path");
    let out = sb.run(&["mcp", ".", "--require-path"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("cannot be used with"),
        "{}",
        stderr(&out)
    );
}

#[test]
fn cli_setup_gemini_cli_warns_about_the_shared_rules_file() {
    let sb = Sandbox::new("setup_gemini_warning");
    let out = sb.run(&["setup", "gemini-cli"]);
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    assert!(
        stdout(&out).contains("~/.gemini/GEMINI.md is also read by Antigravity"),
        "{}",
        stdout(&out)
    );
}

/// What `setup claude-code --write` of 0.9.0 left behind, next to the user's own.
fn old_claude_install(sb: &Sandbox, skill: &str) -> (PathBuf, PathBuf) {
    let config = sb.home().join(".claude.json");
    fs::write(
        &config,
        "{\"numStartups\": 3, \"mcpServers\": {\"a\": {\"command\": \"a\"}, \"context-init\": {\"command\": \"c\"}, \"z\": {\"command\": \"z\"}}}\n",
    )
    .unwrap();
    let dir = sb.home().join(".claude/skills/context-init");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("SKILL.md"), skill).unwrap();
    (config, dir.join("SKILL.md"))
}

const RELEASED_SKILL: &str = include_str!("fixtures/setup/skill-v0.9.0.md");

#[test]
fn cli_setup_remove_shows_the_plan_and_then_applies_it() {
    for skill in [
        RELEASED_SKILL.to_string(),
        RELEASED_SKILL.replace("rtk ", ""),
    ] {
        let sb = Sandbox::new("setup_remove");
        let (config, skill_path) = old_claude_install(&sb, &skill);
        let before = fs::read_to_string(&config).unwrap();

        let out = sb.run(&["setup", "claude-code", "--remove"]);
        assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
        let text = stdout(&out);
        assert!(
            text.contains("context-init") && text.contains("delete:"),
            "{text}"
        );
        assert!(text.contains("--write"), "{text}");
        assert_eq!(fs::read_to_string(&config).unwrap(), before);
        assert!(skill_path.is_file());

        let out = sb.run(&["setup", "claude-code", "--remove", "--write"]);
        assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
        let cfg: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&config).unwrap()).unwrap();
        assert_eq!(cfg["numStartups"], 3);
        let servers: Vec<&String> = cfg["mcpServers"].as_object().unwrap().keys().collect();
        assert_eq!(servers, ["a", "z"]);
        assert!(!skill_path.exists());
        for dir in [sb.home(), skill_path.parent().unwrap().to_path_buf()] {
            assert!(
                fs::read_dir(&dir)
                    .unwrap()
                    .flatten()
                    .any(|e| e.file_name().to_string_lossy().contains(".bak.")),
                "no backup in {}",
                dir.display()
            );
        }

        let after = fs::read_to_string(&config).unwrap();
        let again = sb.run(&["setup", "claude-code", "--remove", "--write"]);
        assert!(
            again.status.success(),
            "{}{}",
            stdout(&again),
            stderr(&again)
        );
        assert!(
            stdout(&again).contains("nothing to remove"),
            "{}",
            stdout(&again)
        );
        assert_eq!(fs::read_to_string(&config).unwrap(), after);
    }
}

#[test]
fn cli_setup_remove_leaves_a_modified_skill_and_names_it() {
    let sb = Sandbox::new("setup_remove_modified");
    let skill = format!("{RELEASED_SKILL}\nmy note\n");
    let (_, skill_path) = old_claude_install(&sb, &skill);
    let out = sb.run(&["setup", "claude-code", "--remove", "--write"]);
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    assert!(
        stdout(&out).contains("kept:") && stdout(&out).contains("SKILL.md"),
        "{}",
        stdout(&out)
    );
    assert_eq!(fs::read_to_string(&skill_path).unwrap(), skill);
}

#[cfg(unix)]
#[test]
fn cli_setup_remove_does_not_follow_symlinks() {
    for link_the_directory in [false, true] {
        let sb = Sandbox::new("setup_remove_symlink");
        let (_, skill_path) = old_claude_install(&sb, RELEASED_SKILL);
        let elsewhere = sb.dir.join("dotfiles");
        fs::create_dir_all(&elsewhere).unwrap();
        fs::write(elsewhere.join("SKILL.md"), RELEASED_SKILL).unwrap();
        let dir = skill_path.parent().unwrap();
        if link_the_directory {
            fs::remove_dir_all(dir).unwrap();
            std::os::unix::fs::symlink(&elsewhere, dir).unwrap();
        } else {
            fs::remove_file(&skill_path).unwrap();
            std::os::unix::fs::symlink(elsewhere.join("SKILL.md"), &skill_path).unwrap();
        }
        let out = sb.run(&["setup", "claude-code", "--remove", "--write"]);
        assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
        assert!(stdout(&out).contains("symbolic link"), "{}", stdout(&out));
        assert!(skill_path.is_file());
        assert_eq!(
            fs::read_to_string(elsewhere.join("SKILL.md")).unwrap(),
            RELEASED_SKILL
        );
    }
}

const BLOCK: &str = "<!-- context-init:begin -->\nrule\n<!-- context-init:end -->";

#[test]
fn antigravity_remove_keeps_block_used_by_gemini_cli() {
    let sb = Sandbox::new("setup_remove_shared_block");
    let gemini = sb.home().join(".gemini");
    fs::create_dir_all(gemini.join("config")).unwrap();
    let entry = "{\"mcpServers\": {\"context-init\": {\"command\": \"c\"}}}\n";
    fs::write(gemini.join("config/mcp_config.json"), entry).unwrap();
    fs::write(gemini.join("settings.json"), entry).unwrap();
    let rules = format!("before\n\n{BLOCK}\nafter\n");
    fs::write(gemini.join("GEMINI.md"), &rules).unwrap();

    let out = sb.run(&["setup", "antigravity", "--remove", "--write"]);
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    assert!(stdout(&out).contains("Gemini CLI"), "{}", stdout(&out));
    assert_eq!(fs::read_to_string(gemini.join("GEMINI.md")).unwrap(), rules);
    assert!(!fs::read_to_string(gemini.join("config/mcp_config.json"))
        .unwrap()
        .contains("context-init"));

    // Removing Gemini CLI too takes the block, and only the block.
    let out = sb.run(&["setup", "all", "--remove", "--write"]);
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    assert_eq!(
        fs::read_to_string(gemini.join("GEMINI.md")).unwrap(),
        "before\n\nafter\n"
    );
}

#[test]
fn cli_telemetry_report_shows_navigation_when_nothing_else_was_recorded() {
    let sb = Sandbox::new("cli_telemetry_navigation");
    let dir = sb.data_home().join("context-init/telemetry/navigation");
    fs::create_dir_all(&dir).unwrap();
    let line = |month: &str, harness: &str| {
        format!(
            "{{\"schema_version\":1,\"timestamp\":\"{month}-01T00:00:00Z\",\"project_id_hash\":\"p\",\"harness\":\"{harness}\",\"session\":\"s\",\"call\":\"c\",\"agent_role\":\"subagent\",\"agent_type\":\"my-agent\",\"action\":\"navigation\",\"decision\":\"none\",\"target\":null,\"lines\":null,\"covered\":false,\"binary_version\":\"0\"}}\n"
        )
    };
    fs::write(dir.join("2026-11.jsonl"), line("2026-11", "antigravity")).unwrap();
    fs::write(dir.join("2026-12.jsonl"), line("2026-12", "claude-code")).unwrap();

    let out = sb.run(&["telemetry", "report"]);
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("### antigravity · subagent"), "{text}");
    assert!(text.contains("### claude-code · subagent"), "{text}");
    assert!(text.contains("`custom` ×1"), "{text}");

    let out = sb.run(&["telemetry", "report", "--month", "2026-12", "--agent-types"]);
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    let text = stdout(&out);
    assert!(!text.contains("antigravity"), "{text}");
    assert!(text.contains("`my-agent` ×1"), "{text}");
}

/// Fields of every result line of a compact search page; the pagination footer is skipped.
fn compact_hits(text: &str) -> Vec<Vec<String>> {
    text.lines()
        .filter(|l| !l.starts_with("[truncated: "))
        .map(|l| l.split('\t').map(str::to_string).collect())
        .collect()
}

fn markdown_ids(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| l.strip_prefix("### `")?.split('`').next())
        .map(str::to_string)
        .collect()
}

#[test]
fn cli_search_compact_prints_one_line_per_hit_in_the_same_order() {
    let sb = Sandbox::new("search_compact");
    sb.write_fixture();
    assert!(sb.run(&["init", ".", "--compact"]).status.success());
    let full = run_ok(&sb, &["search", "run_engine", "."]);
    let short = run_ok(&sb, &["search", "run_engine", ".", "--compact"]);
    let hits = compact_hits(&short);
    assert!(hits.iter().all(|h| h.len() == 3), "{short}");
    let ids: Vec<&str> = hits.iter().map(|h| h[0].as_str()).collect();
    assert_eq!(ids, markdown_ids(&full), "{short}");
    assert!(hits[0][1].parse::<f32>().is_ok(), "{short}");
    assert_eq!(hits[0][2], "src/engine/mod.rs:2", "{short}");
}

#[test]
fn cli_search_compact_marks_a_missing_score_and_address() {
    let sb = Sandbox::new("search_compact_unranked");
    sb.write_fixture();
    assert!(sb.run(&["init", ".", "--compact"]).status.success());
    // Declared after `init`: the scan finds it, BM25 does not.
    let file = sb.project().join("src/store/mod.rs");
    let source = fs::read_to_string(&file).unwrap();
    fs::write(&file, format!("{source}pub fn zzqxlate() {{}}\n")).unwrap();
    let short = run_ok(&sb, &["search", "zzqxlate", ".", "--compact"]);
    let hits = compact_hits(&short);
    assert_eq!(hits.len(), 1, "{short}");
    assert_eq!(hits[0][1..], ["-", "src/store/mod.rs:5"], "{short}");
    let ranked = run_ok(&sb, &["search", "cargo", ".", "--compact"]);
    assert_eq!(compact_hits(&ranked)[0][2], "-", "{ranked}");
}

#[test]
fn cli_search_empty_result_says_what_was_searched() {
    let sb = Sandbox::new("search_compact_empty");
    sb.write_fixture();
    assert!(sb.run(&["init", ".", "--compact"]).status.success());
    let short = run_ok(&sb, &["search", "zzqxnomatch", ".", "--compact"]);
    assert_eq!(
        short,
        "no matches: cards, file names and declarations are searched, not code text; \
         use a text search for words from the code\n"
    );
    let full = run_ok(&sb, &["search", "zzqxnomatch", "."]);
    assert_eq!(
        full,
        "# Search Results for 'zzqxnomatch'\n\nFound 0 matching subsystems:\n\n\
         Search covers subsystem cards, file names and declarations, not the text of the code: \
         use a text search for a word from the code.\n\n\n"
    );
    // `context_search` of the MCP server answers with the same text.
    let project =
        ci_mcp::ResolvedProject::load_with(sb.project(), &Default::default(), None).unwrap();
    let router = ci_llm::RoleRouter::new(project.config.clone(), None).unwrap();
    let reply = ci_mcp::ContextHandler::search(
        &project,
        "zzqxnomatch",
        None,
        &router,
        &ci_core::telemetry::TelemetryScope::disabled(),
    )
    .unwrap();
    assert_eq!(full, format!("{reply}\n"));
}

#[test]
fn cli_search_compact_pages_hold_whole_lines_and_lose_nothing() {
    let sb = Sandbox::new("search_compact_pages");
    sb.write_fixture();
    for i in 0..6 {
        let dir = sb.project().join(format!(
            "src/a_rather_long_module_directory_name_number_{i}"
        ));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("mod.rs"), "pub fn shared_entry() {}\n").unwrap();
    }
    assert!(sb.run(&["init", ".", "--compact"]).status.success());
    let args = ["search", "shared_entry", ".", "--compact"];
    let whole = compact_hits(&run_ok(&sb, &args));
    assert!(whole.len() >= 6, "{whole:?}");
    fs::write(
        sb.project().join(".context-init.toml"),
        "max_response_tokens = 64\n",
    )
    .unwrap();
    let mut seen = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..20 {
        let mut page_args = args.to_vec();
        if let Some(c) = &cursor {
            page_args.extend(["--cursor", c.as_str()]);
        }
        let page = run_ok(&sb, &page_args);
        assert!(!page.contains("\n\n"), "{page}");
        seen.extend(compact_hits(&page));
        cursor = page
            .lines()
            .last()
            .and_then(|l| l.split("next_cursor: \"").nth(1))
            .and_then(|t| t.split('"').next())
            .map(str::to_string);
        if cursor.is_none() {
            break;
        }
    }
    assert!(cursor.is_none(), "paging did not end: {seen:?}");
    assert_eq!(seen, whole);
}

#[test]
fn cli_help_lists_the_commands_that_honor_compact() {
    let sb = Sandbox::new("compact_help");
    let help = run_ok(&sb, &["search", "--help"]);
    for name in ["init", "update", "check", "subsystems", "search", "migrate"] {
        assert!(help.contains(&format!("`{name}`")), "{name}: {help}");
    }
}

/// Pins the output without `--compact`, which is also the MCP `context_search` reply.
#[test]
fn cli_search_without_compact_keeps_its_markdown() {
    let sb = Sandbox::new("search_markdown");
    sb.write_fixture();
    assert!(sb.run(&["init", ".", "--compact"]).status.success());
    let full = run_ok(&sb, &["search", "run_engine", ".", "--top-k", "1"]);
    let project =
        ci_mcp::ResolvedProject::load_with(sb.project(), &Default::default(), None).unwrap();
    let router = ci_llm::RoleRouter::new(project.config.clone(), None).unwrap();
    let reply = ci_mcp::ContextHandler::search_top_k(
        &project,
        "run_engine",
        None,
        &router,
        1,
        false,
        &ci_core::telemetry::TelemetryScope::disabled(),
    )
    .unwrap();
    assert_eq!(full, format!("{reply}\n"));
    assert_eq!(
        full,
        "# Search Results for 'run_engine'\n\nFound 1 matching subsystems:\n\n\
         ### `src_engine` (Engine)\n\
         Подсистема `src/engine` с ключевыми точками входа: src/engine/mod.rs\n\
         > **Score:** 27.07 | **Tags:** Rust (Cargo), src_engine | \
         **Symbols:** pub fn run_engine() -> u32 | **Declared in:** `src/engine/mod.rs:2`\n\n\n"
    );
}

#[test]
fn cli_include_added_later_brings_a_hidden_directory_into_the_base() {
    let sb = Sandbox::new("include_hidden");
    sb.write_fixture();
    let root = sb.project();
    fs::create_dir_all(root.join(".agents/tools")).unwrap();
    fs::write(
        root.join(".agents/tools/check.py"),
        "def verify_agent_rules():\n    return 1\n",
    )
    .unwrap();
    init_committed(&sb);
    let index = root.join(".context-init/knowledge/L0_index.json");
    assert!(!fs::read_to_string(&index).unwrap().contains(".agents"));

    fs::write(
        root.join(".context-init.toml"),
        "[scope]\ninclude = [\"**/*\", \".agents/**\"]\n",
    )
    .unwrap();
    sb.git_in(&root, &["add", "-A"]);
    assert_drift_in(&sb, "agents");

    let update = sb.run(&["update", ".", "--compact"]);
    assert!(update.status.success(), "{}", stderr(&update));
    assert!(fs::read_to_string(&index).unwrap().contains(".agents"));
    assert_clean_check(&sb);

    sb.git_in(&root, &["add", "-A"]);
    sb.git_in(&root, &["commit", "-q", "-m", "include agents"]);
    let again = sb.run(&["update", ".", "--compact"]);
    assert!(again.status.success(), "{}", stderr(&again));
    sb.git_in(&root, &["diff", "--exit-code", "--quiet"]);

    let search = sb.run(&["search", "verify_agent_rules", "."]);
    assert!(search.status.success(), "{}", stderr(&search));
    assert!(
        stdout(&search).contains(".agents/tools/check.py"),
        "{}",
        stdout(&search)
    );
    let pack = sb.run(&["pack", "agents", ".", "--toc"]);
    assert!(pack.status.success(), "{}", stderr(&pack));
    assert!(
        stdout(&pack).contains(".agents/tools/check.py"),
        "{}",
        stdout(&pack)
    );
}

#[test]
fn cli_check_reports_a_public_symbol_change_in_a_script_without_extension() {
    let sb = Sandbox::new("script_drift");
    sb.write_fixture();
    let tool = sb.project().join("bin/tool");
    fs::create_dir_all(sb.project().join("bin")).unwrap();
    // The card lists only the first symbols, so only the digest sees the last one.
    let script = |last: &str| {
        let body: String = (0..40)
            .map(|i| format!("def task_{i}():\n    return {i}\n"))
            .collect();
        format!("#!/usr/bin/env python3\n{body}def {last}():\n    return 1\n")
    };
    fs::write(&tool, script("alpha")).unwrap();
    init_committed(&sb);

    fs::write(&tool, script("beta")).unwrap();
    assert_drift_in(&sb, "bin");

    let update = sb.run(&["update", ".", "--compact"]);
    assert!(update.status.success(), "{}", stderr(&update));
    assert_clean_check(&sb);
    sb.git_in(&sb.project(), &["add", "-A"]);
    sb.git_in(&sb.project(), &["commit", "-q", "-m", "change"]);
    let again = sb.run(&["update", ".", "--compact"]);
    assert!(again.status.success(), "{}", stderr(&again));
    assert_eq!(sb.git_in(&sb.project(), &["status", "--porcelain"]), "");
}

#[test]
fn cli_scripts_without_an_extension_are_indexed_packed_and_found() {
    let sb = Sandbox::new("shebang_scripts");
    sb.write_fixture();
    let bin = sb.project().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let body: String = (0..100)
        .map(|i| format!("def task_{i}(a):\n    return a\n"))
        .collect();
    let script = format!("#!/usr/bin/env python3\n{body}");
    fs::write(bin.join("tool"), &script).unwrap();
    fs::write(bin.join("other.py"), "def other():\n    pass\n").unwrap();
    fs::write(bin.join("LICENSE"), "MIT License\n").unwrap();
    fs::write(bin.join("blob"), b"\x7fELF\0\0\0\x01").unwrap();
    run_ok(&sb, &["init", ".", "--compact"]);

    let index =
        fs::read_to_string(sb.project().join(".context-init/knowledge/L0_index.json")).unwrap();
    assert!(index.contains("\"bin/tool\""), "{index}");
    assert!(
        !index.contains("bin/LICENSE") && !index.contains("bin/blob"),
        "{index}"
    );

    let toc = run_ok(&sb, &["pack", "bin", ".", "--toc"]);
    assert!(
        toc.contains("bin/tool (201L)") && toc.contains("task_0"),
        "{toc}"
    );
    let one = run_ok(&sb, &["pack", "bin", ".", "--files", "bin/tool"]);
    assert!(one.contains("task_99"), "{one}");
    // Past the card's symbols: only reading the script itself finds it.
    let found = run_ok(&sb, &["search", "task_99", "."]);
    assert!(found.contains("`bin/tool:200`"), "{found}");
}

#[test]
fn cli_secret_and_binary_files_without_an_extension_stay_out() {
    let sb = Sandbox::new("shebang_secrets");
    sb.write_fixture();
    let script = "#!/bin/bash\nleak_token() {\n  TOKEN=hunter2\n}\n";
    let secrets = [
        "secrets",
        ".secrets",
        ".env",
        ".envrc",
        ".env-prod",
        ".env_local",
        "credentials",
        ".pgpass",
        "env",
    ];
    let tools = sb.project().join("tools");
    fs::create_dir_all(&tools).unwrap();
    for name in secrets {
        fs::write(tools.join(name), script).unwrap();
    }
    fs::write(tools.join("run"), "#!/bin/sh\nrun_tool() {\n  :\n}\n").unwrap();
    // A zipapp: a shebang line followed by an archive.
    fs::write(
        tools.join("app"),
        b"#!/usr/bin/env python3\nPK\x03\x04\x14\0\0\0def leak_archive():\n",
    )
    .unwrap();
    // A directory named like a secret closes nothing inside.
    for dir in ["secrets", "env"] {
        let dir = tools.join("nested").join(dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("inner"), "#!/bin/sh\ninner_tool() {\n  :\n}\n").unwrap();
    }
    run_ok(&sb, &["init", ".", "--compact"]);

    let index =
        fs::read_to_string(sb.project().join(".context-init/knowledge/L0_index.json")).unwrap();
    for name in secrets.iter().chain(&["app"]) {
        assert!(
            !index.contains(&format!("\"tools/{name}\"")),
            "{name}: {index}"
        );
    }
    assert!(!index.contains("leak_"), "{index}");
    for kept in [
        "tools/run",
        "tools/nested/secrets/inner",
        "tools/nested/env/inner",
    ] {
        assert!(index.contains(&format!("\"{kept}\"")), "{kept}: {index}");
    }

    let packed = run_ok(&sb, &["pack", "all", ".", "--no-compress"]);
    assert!(
        packed.contains("run_tool") && packed.contains("inner_tool"),
        "{packed}"
    );
    assert!(
        !packed.contains("hunter2") && !packed.contains("leak_"),
        "{packed}"
    );
    for query in ["leak_token", "leak_archive"] {
        let found = run_ok(&sb, &["search", query, "."]);
        assert!(!found.contains("tools/"), "{query}: {found}");
    }
}

/// Similar names across subsystems, so that word matching alone picks the wrong one.
fn write_search_fixture(sb: &Sandbox) {
    sb.write_fixture();
    let files = [
        ("status/status.nu", "def status [] { }\n"),
        ("getter/get-status.nu", "def main [] { }\n"),
        ("hooks/guard.sh", "get_status() {\n  :\n}\n"),
        ("report/report.sh", "status_get() {\n  :\n}\n"),
        (
            "layout/layout.zsh",
            "function switch-language-buffer {\n  :\n}\n",
        ),
        (
            "release/publish",
            "#!/usr/bin/env bash\npush_tag() {\n  :\n}\n",
        ),
        ("src/billing/mod.rs", "pub fn create_invoice() {}\n"),
        ("src/billing/payment.rs", "pub fn charge_payment() {}\n"),
        (
            "src/costing/mod.rs",
            "pub fn РассчитатьСебестоимость() {}\n",
        ),
    ];
    for (rel, text) in files {
        let path = sb.project().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

#[test]
fn cli_search_finds_the_owner_of_every_exact_name_and_phrase() {
    let sb = Sandbox::new("search_queries");
    write_search_fixture(&sb);
    assert!(sb.run(&["init", ".", "--compact"]).status.success());
    // (query, subsystem, how high it has to be)
    let table = [
        ("status.nu", "status", 1),
        ("get-status.nu", "getter", 1),
        ("почему падает getter/get-status.nu", "getter", 1),
        ("layout.zsh", "layout", 1),
        ("publish", "release", 1),
        ("billing/payment.rs", "src_billing", 1),
        ("get_status", "hooks", 1),
        ("status_get", "report", 1),
        ("switch-language-buffer", "layout", 1),
        ("push_tag", "release", 1),
        ("charge_payment", "src_billing", 1),
        ("run_engine", "src_engine", 1),
        ("create an invoice", "src_billing", 3),
        ("payment charge", "src_billing", 3),
        ("расчёт себестоимости", "src_costing", 3),
        ("language layout buffer", "layout", 3),
    ];
    let misses: Vec<String> = table
        .iter()
        .filter_map(|&(query, id, place)| {
            let out = run_ok(&sb, &["search", query, ".", "--compact"]);
            let found = compact_hits(&out)
                .iter()
                .position(|h| h[0] == id)
                .map(|i| i + 1);
            (!found.is_some_and(|p| p <= place)).then(|| format!("{query}: {found:?}\n{out}"))
        })
        .collect();
    assert!(
        misses.is_empty(),
        "{} misses:\n{}",
        misses.len(),
        misses.join("")
    );
}
