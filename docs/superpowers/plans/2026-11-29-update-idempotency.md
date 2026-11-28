# Update Idempotency Implementation Plan

Context packed: `crates_ci-core_git`, `crates_ci-core_analysis_generator`, `crates_ci-core_storage`, `crates_ci-core_openviking`, `crates_ci-core_analysis_detector`, `crates_ci-mcp_pipeline`, `crates_ci-mcp_handlers`, `src_cli`

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Make `context-init update` and `context-init check` idempotent across uncommitted edits, single-commit source+KB commits, new untracked directories, and `AGENTS.md` updates by hashing directory working-tree contents into `source.blob_sha`, short-circuiting staleness on matching content hashes, migrating clean hand-edited 40-hex cards, and ordering `custom` commands deterministically.

**Architecture:** Replace Git's `HEAD`-only directory tree SHA with a deterministic SHA-256 over sorted `<rel_path>:<blob_sha>\n` built once per `RepoGitSnapshot` by merging `HEAD` leaf `tree_entries` with `--untracked-files=all` `status_entries` (and one batched `git hash-object --stdin-paths` for dirty regular files, in-process SHA-1 for symlinks, and `read_head_commit_in_process` for dirty submodules). Short-circuit `check_subsystem_staleness_cached` when `is_hex_sha(&recorded_commit)` and `current_blob == Some(recorded_blob)`, transparently migrate clean 40-hex hand-edited directory cards in `update_with_options`, and switch `custom` command maps to `BTreeMap`.

**Tech Stack:** Rust 2021 workspace (`ci-core`, `ci-mcp`, CLI binary), `sha2`, `serde`/`serde_json`, `cargo-nextest` via `mise`.

**Spec:** [docs/superpowers/specs/2026-11-28-update-idempotency-design.md](../specs/2026-11-28-update-idempotency-design.md)
**ADR:** [docs/adr/0001-working-tree-content-hash-for-card-freshness.md](../../adr/0001-working-tree-content-hash-for-card-freshness.md)

## Global Constraints

- Preserve self-contained `check_frontmatter_staleness` (uses only `frontmatter.directory`, no `L0_index.json` dependency).
- Do not change OKF frontmatter schema or remove `source.commit_sha`.
- Keep `RepoGitSnapshot` single-snapshot performance: 0 extra git processes on clean repos, at most 1 batched `git hash-object --stdin-paths` when dirty regular files exist; no per-file git spawns for clean tracked files.
- Maintain option-injection protection (`is_hex_sha` / `reject_option_like`) on `recorded_commit_sha`.
- No new external crate dependencies (implement RFC 3174 SHA-1 for symlinks in-process inside `crates/ci-core/src/git.rs`).
- All shell commands use `rtk` prefix; task runner is `mise` (`rtk mise run test`, `rtk mise run lint`); commits follow Conventional Commits (`<type>(<scope>): <subject>`).

## Review Focus

1. **`git rm --cached` on a gitignored file (`D ` in `status_entries` while file remains on disk):** must be dropped from the working-tree directory hash before commit (not kept via `full_path.exists()`), so pre-commit and post-commit hashes match (pinned in Task 2).
2. **Staged rename (`R  new\0old\0`) and rename-then-delete (`RD`):** `orig_path` must be removed from the merged map and `new` included only when not deleted in the working tree (pinned in Task 2).
3. **Dirty file paths containing spaces, non-ASCII/Cyrillic, or `"` / `\`:** `git hash-object --stdin-paths` treats quoted/escaped lines specially, so special paths must fall back to `git hash-object -- <path>` without failing or dropping from the hash (pinned in Task 2).
4. **Empty `recorded_commit_sha: ""` or option-like `--output=...` paired with a matching `recorded_blob_sha`:** must NOT short-circuit to fresh (`stale = true`) and must never pass option-like revisions to `git` (pinned in Task 3).
5. **Hand-edited 40-hex directory card when the directory has uncommitted edits:** `update_with_options` must NOT migrate `source.blob_sha` on a dirty directory; migration applies only when the directory is clean and its 40-hex SHA matches the native git tree SHA (pinned in Task 4).

---

### Task 1: Deterministic `BTreeMap` for `ProjectCommands.custom` and `MiseTasks.custom`

**Files:**
- Modify: `crates/ci-core/src/storage.rs:15,390-400`
- Modify: `crates/ci-core/src/analysis/detector/mise.rs:1,5-14`
- Test: `crates/ci-core/src/analysis/generator.rs`

**Interfaces:**
- Consumes: none.
- Produces:
  - `ProjectCommands::custom: BTreeMap<String, String>` (`crates/ci-core/src/storage.rs`) with `#[serde(default, skip_serializing_if = "BTreeMap::is_empty")]`.
  - `MiseTasks::custom: BTreeMap<String, String>` (`crates/ci-core/src/analysis/detector/mise.rs`).

- [ ] **Step 1: Write the failing test**

Add test `l0_index_and_commands_markdown_sort_custom_commands_deterministically` in `crates/ci-core/src/analysis/generator.rs` (`mod tests`):
- Construct a `ProjectAnalysis` whose `commands.custom` inserts keys `"zeta"`, `"alpha"`, `"mid"`, `"beta"`, `"omega"` (enough keys to expose `HashMap` iteration order variance).
- Assert `render_commands_markdown(&analysis)` contains `"| `alpha` |"` before `"| `beta` |"` before `"| `mid` |"` before `"| `omega` |"` before `"| `zeta` |"`.
- Serialize `L0Index` with `render_l0_json(&index)` and assert `"\"alpha\""` appears before `"\"beta\""` before `"\"mid\""` before `"\"omega\""` before `"\"zeta\""` in the JSON output.

- [ ] **Step 2: Run test to verify it fails (or verify non-determinism before type change)**

Run: `rtk cargo nextest run -p ci-core l0_index_and_commands_markdown_sort_custom_commands_deterministically`
Expected: FAIL on unsorted `HashMap` key order (or compile check once `BTreeMap` type assertion `let _: &std::collections::BTreeMap<String, String> = &analysis.commands.custom;` is included in the test). Include the `BTreeMap` type assertion in the test so Step 2 is a deterministic red fail before implementation.

- [ ] **Step 3: Switch `custom` fields to `BTreeMap<String, String>`**

- In `crates/ci-core/src/storage.rs`: replace `use std::collections::HashMap;` with `BTreeMap` (if unused elsewhere) and change `ProjectCommands::custom` to `pub custom: BTreeMap<String, String>` with `#[serde(default, skip_serializing_if = "BTreeMap::is_empty")]`.
- In `crates/ci-core/src/analysis/detector/mise.rs`: replace `use std::collections::HashMap;` with `use std::collections::BTreeMap;` and change `MiseTasks::custom` to `pub custom: BTreeMap<String, String>`.

- [ ] **Step 4: Run targeted tests to verify pass**

Run: `rtk cargo nextest run -p ci-core l0_index_and_commands_markdown_sort_custom_commands_deterministically -E 'test(mise) | test(commands)'`
Expected: PASS across all matched tests, zero warnings.

- [ ] **Step 5: Commit**

```bash
rtk git add crates/ci-core/src/storage.rs crates/ci-core/src/analysis/detector/mise.rs crates/ci-core/src/analysis/generator.rs
rtk git commit -m "fix(core): use BTreeMap for custom commands to ensure deterministic output"
```

---

### Task 2: Working-Tree Directory SHA-256 & `--untracked-files=all` in `git.rs`

**Files:**
- Modify: `crates/ci-core/src/git.rs` (`RepoGitSnapshot`, `SystemGitBackend::status_porcelain_z`, `SystemGitBackend::repo_snapshot`, `SystemGitBackend::blob_sha`, helpers, and `mod tests`)

**Interfaces:**
- Consumes: `read_head_commit_in_process(&Path) -> Option<String>`, `normalize_path`, `sha2::Sha256`.
- Produces:
  - `RepoGitSnapshot`: adds `#[serde(default, skip)] #[schemars(skip)] pub dirty_blobs: BTreeMap<String, String>` (keyed by normalized repo-root-relative path).
  - `RepoGitSnapshot::blob_sha_for(&self, repo_root: &Path, relative_path: &Path) -> Result<Option<String>>` — returns 64-hex working-tree SHA-256 for directories, git blob SHA for single files, `Ok(None)` for missing or empty/ignored-only directories.
  - `RepoGitSnapshot::native_tree_sha(&self, relative_path: &Path) -> Option<&str>` — returns `HEAD`'s native 40-hex git tree SHA for `relative_path` (scoped by `repo_prefix`: `root_tree_sha` when `is_root && repo_prefix.is_empty()`, else `tree_entries[scoped_dir]` when `object_type == "tree"`).
  - `RepoGitSnapshot::is_dir_clean(&self, relative_path: &Path) -> bool` — returns `true` iff no `status_entries` (`path` or `orig_path`) fall under `{repo_prefix}{dir}` (ignoring `{repo_prefix}.context-init/` and `{repo_prefix}AGENTS.md` when `relative_path` is `"."`).
  - `SystemGitBackend::status_porcelain_z` — invokes `git status --porcelain=v1 -z --untracked-files=all`.
  - `SystemGitBackend::blob_sha` — for directories delegates to `self.repo_snapshot(repo_root)?.blob_sha_for(repo_root, relative_path)` so it matches `RepoGitSnapshot::blob_sha_for` byte-for-byte.

- [ ] **Step 1: Write failing unit tests in `crates/ci-core/src/git.rs`**

Add tests in `crates/ci-core/src/git.rs` (`mod tests`):
1. `directory_blob_sha_matches_across_dirty_edit_and_commit_and_excludes_kb_and_agents_md`:
   - Init git repo with `src/a.rs`, `src/sub/b.rs`, `AGENTS.md`, `.context-init/knowledge/L0_index.json`; commit.
   - Assert `blob_sha(".")` and `blob_sha("src")` are 64-hex SHA-256 digests (`len() == 64`, all ASCII hex).
   - Edit `src/sub/b.rs` (uncommitted): capture `dirty_src = snap.blob_sha_for(root, "src")` and `dirty_root = snap.blob_sha_for(root, ".")`; assert both differ from clean committed hashes and match `SystemGitBackend::blob_sha`.
   - Modify `.context-init/knowledge/L0_index.json` and `AGENTS.md`: assert `snap.blob_sha_for(root, ".") == dirty_root` (excluded!).
   - Commit everything: assert clean `snap.blob_sha_for(root, "src") == dirty_src` and `snap.blob_sha_for(root, ".") == dirty_root`!
2. `directory_blob_sha_handles_untracked_dirs_renames_deletes_cached_ignored_and_empty_dirs`:
   - Create untracked directory `src/new_mod/x.rs` (no `git add`): assert `status_porcelain_z` expands `src/new_mod/x.rs`, `blob_sha("src/new_mod")` returns `Some(64-hex)`, and equals post-commit `blob_sha("src/new_mod")`.
   - Create empty dir `empty_dir/` and gitignored-only dir `ignored_dir/secret.log` (listed in `.gitignore`): assert `blob_sha` returns `Ok(None)` for both.
   - Review Focus #1: track `src/drop.log`, add `drop.log` to `.gitignore`, run `git rm --cached src/drop.log` (file remains on disk, status `D `): assert `dirty_sha == post_commit_sha`.
   - Review Focus #2: `git mv src/a.rs src/a_renamed.rs` (`R `): assert `dirty_sha == post_commit_sha`; then rename and remove working-tree copy (`RD`): assert renamed path is excluded before commit and matches post-commit state.
3. `directory_blob_sha_handles_symlinks_submodules_and_special_filenames`:
   - Review Focus #3: create dirty/untracked file with spaces, UTF-8 Cyrillic, and quotes/backslashes (where OS allows, e.g. `src/файл с пробелом.rs` and `src/"quoted".rs` on unix): assert dirty `blob_sha("src")` equals post-commit `blob_sha("src")`.
   - On `#[cfg(unix)]`: create symlink `src/link.rs -> a.rs` (untracked, then committed; also modified target): assert `git_blob_sha1(b"a.rs")` equals `git rev-parse HEAD:src/link.rs` and dirty `blob_sha("src") == post_commit blob_sha("src")`.
   - Submodule (`160000 commit`): create child git repo, add via `git -c protocol.file.allow=always submodule add`, commit; assert clean `blob_sha(".")` includes gitlink SHA; commit new commit inside submodule (dirty superproject status ` M sub`), assert dirty `blob_sha(".")` differs from old and equals post-superproject-commit `blob_sha(".")`.
4. `directory_blob_sha_respects_crlf_clean_filter`:
   - Configure `core.autocrlf = true` in temp repo, write `src/crlf.rs` with `\r\n`, capture dirty `blob_sha("src")`, `git add && git commit`, assert post-commit `blob_sha("src") == dirty_sha`.
5. `nested_project_directory_blob_sha_scopes_to_repo_prefix`:
   - Update existing nested project test (`git.rs:1380-1423`): assert for project in `proj/` that `snap.blob_sha_for(&proj, ".")` and `snap.blob_sha_for(&proj, "src")` ignore edits to repo-root `src/x.rs`, exclude `proj/.context-init/` and `proj/AGENTS.md`, and match `SystemGitBackend::blob_sha(&proj, ...)` byte-for-byte.

- [ ] **Step 2: Run tests to verify they fail**

Run: `rtk cargo nextest run -p ci-core directory_blob_sha`
Expected: FAIL (existing `blob_sha` returns 40-hex `HEAD` tree SHA and ignores dirty edits).

- [ ] **Step 3: Implement working-tree directory SHA-256 and snapshot helpers in `crates/ci-core/src/git.rs`**

Implementation specification:
- `SystemGitBackend::status_porcelain_z`: run `&["status", "--porcelain=v1", "-z", "--untracked-files=all"]`.
- Pure-Rust `fn git_blob_sha1(data: &[u8]) -> String`: standard RFC 3174 SHA-1 over `format!("blob {}\0", data.len()).as_bytes()` followed by `data`, formatted as 40 lowercase hex chars.
- `SystemGitBackend::hash_objects_batch(&self, repo_root: &Path, paths: &[String]) -> Result<BTreeMap<String, String>>`:
  - Partition `paths` into safe single-line paths (no `\n`, `\r`, `"`, `\`) and special paths.
  - For safe paths (if non-empty): spawn one `git -C <toplevel_or_repo_root> hash-object --stdin-paths`, write `<path>\n` to stdin, read 1 SHA line per input path; if output line count mismatches or command fails, fall back per-path to `self.hash_object(...)`.
  - For special paths: call `self.hash_object(repo_root, path)` individually (uses `-- <path>`, safe against all characters).
  - Note on path base: `status_entries` paths are relative to the **git repository toplevel** (`repo_root` minus `repo_prefix`). Convert `repo_path` to `rel_from_repo_root` by stripping `repo_prefix` before passing to `run_git(repo_root, ...)`, and skip status entries outside `repo_prefix` when populating `dirty_blobs`!
- `SystemGitBackend::repo_snapshot`:
  - Resolve `repo_prefix` even on unborn `HEAD` (fall back to `git rev-parse --show-prefix` inside the unborn-HEAD branch so nested unborn repos still populate `repo_prefix` and `dirty_blobs`).
  - Populate `dirty_blobs: BTreeMap<String, String>` once for all `status_entries` inside `repo_prefix` whose file exists in the working tree and is not deleted (`index_status != 'D'` or `worktree_status == '?'`, and `worktree_status != 'D'`):
    - If `symlink_metadata(&full_path).file_type().is_symlink()`: hash `std::fs::read_link(&full_path)` OS bytes via `git_blob_sha1`.
    - Else if `full_path.is_dir()` and (`tree_entries.get(repo_path)` has `object_type == "commit"` or `resolve_git_dir(&full_path).is_some()`): read `read_head_commit_in_process(&full_path)`.
    - Else if `full_path.is_file()`: collect into batch for `hash_objects_batch`.
- Directory hashing helper `RepoGitSnapshot::dir_blob_sha(&self, repo_root: &Path, norm_rel: &str, is_root: bool) -> Result<Option<String>>`:
  - Compute `dir_prefix = if is_root { self.repo_prefix.clone() } else { format!("{}{norm_rel}/", self.repo_prefix) }`.
  - Exclusion predicate `is_excluded_root_path(repo_path)`: when `is_root`, returns `true` for `{repo_prefix}.context-init/...`, `{repo_prefix}.context-init`, and `{repo_prefix}AGENTS.md`.
  - Build `entries: BTreeMap<String, String>` (key = path relative to `repo_root`, i.e., `repo_path.strip_prefix(&self.repo_prefix)`):
    1. Seed from `self.tree_entries` where `entry.object_type != "tree"`, key starts with `dir_prefix`, and `!is_excluded_root_path(key)`.
    2. Apply `self.status_entries` in order:
       - If `entry.orig_path` matches `dir_prefix` and `!is_excluded_root_path`: remove `orig_rel` from `entries`.
       - If `entry.path` matches `dir_prefix` and `!is_excluded_root_path`:
         - If deleted (`entry.worktree_status == 'D'` or (`entry.index_status == 'D'` && `entry.worktree_status == ' '`)): remove `rel` from `entries`.
         - Else if `let Some(sha) = self.dirty_blobs.get(&entry.path)`: insert `(rel, sha.clone())`.
         - Else (fallback for manually constructed snapshots without `dirty_blobs`): hash on disk (symlink / submodule / `hash_object`) if present, else remove.
  - If `entries.is_empty()`: return `Ok(None)`.
  - Hash sorted `<rel>:<sha>\n` with `Sha256` and return `Ok(Some(format!("{:x}", hasher.finalize())))`.
- `RepoGitSnapshot::blob_sha_for`:
  - For `full_path.is_file()` (or symlink to file — check `symlink_metadata` first so broken symlinks aren't missed): keep clean-tracked fast path (`tree_entries`), else check `dirty_blobs`, else symlink `git_blob_sha1` / `hash_object`.
  - For `full_path.is_dir()` (or `is_root`): call `self.dir_blob_sha(repo_root, &norm_rel, is_root)`.
- `RepoGitSnapshot::native_tree_sha(&self, relative_path: &Path) -> Option<&str>` and `RepoGitSnapshot::is_dir_clean(&self, relative_path: &Path) -> bool`:
  - `native_tree_sha`: for `is_root && self.repo_prefix.is_empty()` return `self.root_tree_sha.as_deref()`; else look up `tree_key = format!("{}{}", self.repo_prefix, norm_rel).trim_end_matches('/')` in `self.tree_entries` filtering `object_type == "tree"`.
  - `is_dir_clean`: returns `true` iff no `status_entries` (`path` or `orig_path`) matches `{repo_prefix}{norm_rel}` (ignoring `{repo_prefix}.context-init/` and `{repo_prefix}AGENTS.md` when `is_root`).
- `SystemGitBackend::blob_sha`: for directories (`is_root || full_path.is_dir()`), call `let Ok(snap) = self.repo_snapshot(repo_root) else { return Ok(None); };` and delegate to `snap.blob_sha_for(repo_root, relative_path)` (preserving `Ok(None)` outside Git). For single files, handle symlink via `git_blob_sha1` if symlink else `self.hash_object`.

- [ ] **Step 4: Run tests to verify pass**

Run: `rtk cargo nextest run -p ci-core -E 'test(git::tests)'`
Expected: PASS on all new and updated `git::tests` (including `assert_parity` on normal, dirty, unborn, and nested `repo_prefix` repos).

- [ ] **Step 5: Commit**

```bash
rtk git add crates/ci-core/src/git.rs
rtk git commit -m "feat(git): compute working-tree SHA-256 for directories with batched dirty hashing"
```

---

### Task 3: Short-Circuit Staleness Rule in `check_subsystem_staleness_cached`

**Files:**
- Modify: `crates/ci-core/src/git.rs:101-219` (`check_subsystem_staleness_cached`, plus `mod tests`)
- Test: `crates/ci-core/src/lib.rs` (existing staleness & security tests)

**Interfaces:**
- Consumes: Task 2's `snapshot_paths_tree_sha` / `RepoGitSnapshot::blob_sha_for` / `SystemGitBackend::blob_sha`.
- Produces:
  - `check_subsystem_staleness_cached(...) -> Result<StalenessReport>` with early fresh return when `is_hex_sha(&recorded_commit) && !recorded_blob.is_empty() && current_blob.as_deref() == Some(recorded_blob.as_str())`, and `stale = true` when `recorded_commit` is empty or invalid.

- [ ] **Step 1: Write failing unit tests in `crates/ci-core/src/git.rs`**

Add tests in `crates/ci-core/src/git.rs` (`mod tests`):
1. `staleness_short_circuits_fresh_for_pre_commit_post_commit_and_rebased_matching_blob`:
   - Init repo with `src/lib.rs`, commit `c1`.
   - Edit `src/lib.rs` (uncommitted), compute `dirty_blob = snap.blob_sha_for(root, "src")`.
   - Pre-commit check with `(recorded_commit = c1, recorded_blob = dirty_blob)`: assert `!report.stale`, `report.changed_files.is_empty()`, `report.diff_stat.is_empty()`.
   - Commit `c2` containing the edit: check with `(recorded_commit = c1, recorded_blob = dirty_blob)`: assert `!report.stale`, `report.changed_files.is_empty()`, and assert `diffs` cache remained empty (`diffs.is_empty()`, proving `git diff` was NOT invoked!).
   - Rebased/vanished commit `(recorded_commit = "deadbeef".repeat(5), recorded_blob = dirty_blob)`: assert `!report.stale`, `diffs.is_empty()`.
   - Subsequent edit to `src/lib.rs`: check with `(recorded_commit = c1, recorded_blob = dirty_blob)`: assert `report.stale` is `true`.
2. `staleness_rejects_empty_or_option_like_commit_even_when_blob_matches` (Review Focus #4):
   - With `recorded_blob == current_blob`:
     - `recorded_commit = ""` -> assert `report.stale == true`.
     - `recorded_commit = "--output=pwned"` -> assert `report.stale == true` and file `pwned` was NOT created.
   - With `recorded_commit = head` and `recorded_blob = ""` -> assert `report.stale == true`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `rtk cargo nextest run -p ci-core staleness_short_circuits_fresh_for_pre_commit_post_commit_and_rebased_matching_blob staleness_rejects_empty_or_option_like_commit_even_when_blob_matches`
Expected: FAIL (pre-commit dirty `status_entries`, post-commit `git diff`, and empty `recorded_commit` currently produce opposite `stale` flags).

- [ ] **Step 3: Implement short-circuit and strict `recorded_commit_ok` in `check_subsystem_staleness_cached`**

In `crates/ci-core/src/git.rs` (`check_subsystem_staleness_cached`):
- Change `let recorded_commit_ok = is_hex_sha(&recorded_commit);` (non-empty valid hex required).
- Immediately after computing `current_blob`:
  ```rust
  if recorded_commit_ok
      && !recorded_blob.is_empty()
      && current_blob.as_deref() == Some(recorded_blob.as_str())
  {
      return Ok(StalenessReport {
          stale: false,
          recorded_commit_sha: recorded_commit,
          current_commit_sha: current_commit,
          recorded_blob_sha: recorded_blob,
          current_blob_sha: current_blob,
          changed_files: Vec::new(),
          diff_stat: String::new(),
      });
  }
  ```
- Keep the existing `diff_name_only`, `status_entries`, `blob_mismatch`, `commit_lookup_failed`, and `diff_stat` logic untouched for the stale path.

- [ ] **Step 4: Run targeted tests across `ci-core` and `ci-mcp`**

Run: `rtk cargo nextest run -p ci-core -p ci-mcp -E 'test(staleness) | test(stale)'`
Expected: PASS (including `stale_cards_with_one_recorded_commit_share_one_diff_lookup`, `staleness_ignores_option_like_shas_from_untrusted_frontmatter`, and both new tests).

- [ ] **Step 5: Commit**

```bash
rtk git add crates/ci-core/src/git.rs
rtk git commit -m "fix(git): short-circuit staleness when working-tree blob_sha matches"
```

---

### Task 4: Hand-Edited 40-Hex Card Migration & End-to-End Idempotency Tests

**Files:**
- Modify: `crates/ci-core/src/analysis/generator.rs` (`GitCtx`, `update_with_options`, plus `mod tests`)
- Modify: `tests/cli.rs` (add end-to-end CLI idempotency test)

**Interfaces:**
- Consumes:
  - Task 1's deterministic `BTreeMap` `ProjectCommands.custom`.
  - Task 2's `RepoGitSnapshot::native_tree_sha(&self, relative_path: &Path) -> Option<&str>`, `RepoGitSnapshot::is_dir_clean(&self, relative_path: &Path) -> bool`, `RepoGitSnapshot::blob_sha_for`.
  - Task 3's short-circuit `check_subsystem_staleness_cached`.
- Produces:
  - `GitCtx::migrate_legacy_dir_blob_sha(&self, disk: &str, root: &Path) -> Option<String>` in `crates/ci-core/src/analysis/generator.rs`: returns updated OKF markdown with only `source.blob_sha` upgraded from 40-hex native git tree SHA to 64-hex working-tree SHA-256 when the directory is clean, else `None`.
  - `update_with_options` invokes `migrate_legacy_dir_blob_sha` for non-pristine (`!owned`) cards and appends `(card, migrated)` to `rendered` when `Some`.

- [ ] **Step 1: Write failing unit tests in `crates/ci-core/src/analysis/generator.rs` and E2E test in `tests/cli.rs`**

1. In `crates/ci-core/src/analysis/generator.rs` (`mod tests`):
   - `update_migrates_clean_hand_edited_40hex_dir_card_without_touching_body`:
     - Generate KB in temp git repo, commit all.
     - Hand-edit a directory card's body (`"Custom human notes.\n"`) and replace its `source.blob_sha` with the directory's native 40-hex git tree SHA (`git rev-parse HEAD:<dir>`).
     - Run `update`: assert card body still contains `"Custom human notes."`, `source.blob_sha.len() == 64`, `source.commit_sha` unchanged, and `check_card_staleness` reports `!report.stale`.
   - `update_does_not_migrate_dirty_hand_edited_40hex_dir_card` (Review Focus #5):
     - Same setup, then edit a source file inside that directory (uncommitted) before running `update`.
     - Assert `update` leaves the card's 40-hex `source.blob_sha` untouched and `check_card_staleness` reports `report.stale == true`.
   - `update_idempotent_on_root_subsystem_even_when_agents_md_changes`:
     - Flat git repo with root `.` subsystem + `AGENTS.md`; edit source, run `update(..., Some(StorageMode::Repo))` (modifying `AGENTS.md`), commit all, run `update(..., Some(StorageMode::Repo))` again: assert `git status --porcelain` is empty and all cards report `!report.stale`.
2. In `tests/cli.rs`:
   - `cli_edit_update_commit_update_is_idempotent_and_check_is_fresh`:
     - Init temp git repo with fixture + `mise.toml` containing multiple custom tasks (`zeta`, `alpha`, `mid`, `beta`), run `init . --compact`, commit all.
     - Edit a source file (`src/api/mod.rs`), run `update . --compact`.
     - Pre-commit: run `check . --exit-code --compact` -> assert exit code 0!
     - Commit all (`git add -A && git commit`), run `update . --compact` -> assert `git status --porcelain` is empty AND `check . --exit-code --compact` exits 0!
     - Create a new untracked directory + file (`src/new_mod/mod.rs`), run `update . --compact`, commit all, run `update . --compact` -> assert `git status --porcelain` is empty and `check . --exit-code --compact` exits 0!
     - Edit `src/api/mod.rs` again -> assert `check . --exit-code --compact` exits non-zero (stale detected), then `update . --compact` updates the card cleanly.

- [ ] **Step 2: Run tests to verify they fail**

Run: `rtk cargo nextest run -p ci-core update_migrates_clean_hand_edited_40hex_dir_card_without_touching_body update_does_not_migrate_dirty_hand_edited_40hex_dir_card`
Expected: FAIL (`update_with_options` currently skips `!owned` cards completely, leaving 40-hex `blob_sha` stale).

- [ ] **Step 3: Implement `GitCtx::migrate_legacy_dir_blob_sha` in `crates/ci-core/src/analysis/generator.rs`**

In `crates/ci-core/src/analysis/generator.rs`:
- Add `GitCtx::migrate_legacy_dir_blob_sha(&self, disk: &str, root: &Path) -> Option<String>`:
  1. Require `let Some(snap) = &self.snapshot` with `snap.is_batched() && !snap.unborn_head`.
  2. Parse `let mut card = OkfCard::parse(disk).ok()?;`.
  3. Require `card.frontmatter.source.kind == "git"` and `card.frontmatter.source.blob_sha.len() == 40` (all ASCII hex).
  4. Resolve `dir = Path::new(&card.frontmatter.directory)`; require directory exists on disk (`is_root || root.join(dir).is_dir()`).
  5. Require `snap.native_tree_sha(dir) == Some(card.frontmatter.source.blob_sha.as_str())` AND `snap.is_dir_clean(dir)`.
  6. Compute `let new_blob = snap.blob_sha_for(root, dir).ok()??;`.
  7. If `new_blob == card.frontmatter.source.blob_sha`, return `None`.
  8. Set `card.frontmatter.source.blob_sha = new_blob;` and return `Some(card.to_markdown())`.
- In `update_with_options` (inside the loop over `&index.subsystems`):
  ```rust
  if owned {
      let content = card_content(&card, sub, analysis, "update", &mut git, &mut cards);
      rendered.push((card, content));
  } else if let Some(disk) = cached_card(&mut cards, &card) {
      if let Some(migrated) = git.migrate_legacy_dir_blob_sha(disk, &analysis.root_dir) {
          rendered.push((card, migrated));
      }
  }
  ```

- [ ] **Step 4: Run targeted tests, then full workspace test & lint gate**

Run:
```bash
rtk cargo nextest run -p ci-core update_migrates_clean_hand_edited_40hex_dir_card_without_touching_body update_does_not_migrate_dirty_hand_edited_40hex_dir_card update_idempotent_on_root_subsystem_even_when_agents_md_changes && rtk cargo nextest run --test cli cli_edit_update_commit_update_is_idempotent_and_check_is_fresh
```
Expected: PASS.

Then run the full phase verification gate:
```bash
rtk mise run test && rtk mise run lint && rtk cargo fmt --all -- --check
```
Expected: all workspace tests pass, clippy clean with `-D warnings`, formatting clean.

- [ ] **Step 5: Commit and refresh knowledge base**

```bash
rtk git add crates/ci-core/src/analysis/generator.rs tests/cli.rs
rtk git commit -m "feat(generator): migrate clean 40-hex hand-edited cards and add e2e idempotency tests"
rtk context-init update . --compact --prune
rtk mise run check
```
Expected: `context-init check` passes with zero drift; commit any `.context-init/knowledge/` updates if changed.
