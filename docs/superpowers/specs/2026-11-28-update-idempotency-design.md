# Design: Idempotent `context-init update` When Sources Are Unchanged

Context packed: `crates_ci-core_analysis_generator`, `crates_ci-core_git`, `crates_ci-core_openviking`, `src_cli`, `crates_ci-mcp_pipeline`

## Intent & Why
Prevent `context-init update` (and `context-init check`) from marking cards stale or rewriting `.context-init/knowledge/` after a commit that includes both source edits and the updated knowledge base. Without this, every commit leaves the working tree dirty on the next `update` and forces a second commit.

## Goals, Non-Goals, Anti-Goals
- **Goals:**
  - `edit source → update → commit all → update` produces an empty `git diff`.
  - `create new dir/file → update → commit all → update` produces an empty `git diff`.
  - `context-init check` reports cards as fresh both before commit (`edit → update → check`) and after commit (as well as after `rebase`/`amend` when content matches).
  - Real source changes (uncommitted or committed) still mark cards stale and trigger updates.
  - `L0_index.json` and `cli/commands.md` are byte-deterministic across runs.
  - Existing clean hand-edited directory cards migrate from 40-hex git tree SHAs to 64-hex SHA-256 without losing manual bodies or becoming permanently stale.
- **Non-Goals:** Changing OKF frontmatter schema or removing `source.commit_sha`.
- **Anti-Goals:** Silencing `update` while leaving `check` permanently stale; spawning per-file git processes for clean tracked files.

## Constraints
- Preserve self-contained `check_frontmatter_staleness` (uses only `frontmatter.directory`, no `L0_index.json` dependency).
- Keep `RepoGitSnapshot` single-snapshot performance (0 extra git processes on clean repos, at most 1 batched `git hash-object --stdin-paths` when dirty regular files exist).
- Maintain option-injection protection (`is_hex_sha` / `reject_option_like`) on `recorded_commit_sha`.

## Approaches
1. **Working-tree SHA-256 over `RepoGitSnapshot` (picked):** Compute directory `blob_sha` from `tree_entries` + `status_entries` (scoped by `repo_prefix`, excluding `.context-init/` and root `AGENTS.md` for `.`), and short-circuit matching non-empty `recorded_blob_sha == current_blob_sha` as fresh when `recorded_commit_sha` is a non-empty valid hex SHA. Trade-off: directory `blob_sha` format changes from 40-hex git tree SHA to 64-hex SHA-256 (one-time card refresh, plus transparent stamp migration for clean hand-edited cards in `update`).
2. **Native git tree SHA via temporary index / manual git tree serialization (rejected):** Keeps 40-hex git tree SHAs for clean subdirectories, but adds high complexity (modes, symlinks, submodules, `.gitignore`) and still needs special-casing for `.`.

## Decided Architecture
- **Determinism (`storage.rs`, `detector/mise.rs`):** Change `ProjectCommands.custom` and `MiseTasks.custom` from `HashMap<String, String>` to `BTreeMap<String, String>`.
- **Untracked directory expansion (`git.rs`):** Pass `--untracked-files=all` in `SystemGitBackend::status_porcelain_z` so new untracked directories expand into individual files respecting `.gitignore` regardless of user `status.showUntrackedFiles` config.
- **Directory working-tree `blob_sha` (`git.rs`):**
  - `RepoGitSnapshot::blob_sha_for` and `SystemGitBackend::blob_sha` share one deterministic SHA-256 computation over sorted `<rel_path>:<blob_sha>\n` for directories.
  - Scope lookups by `repo_prefix` (`{repo_prefix}` for `.`, `{repo_prefix}{dir}/` for subdirectories) and strip `{repo_prefix}` from hashed paths so nested monorepo projects hash only their own subtree.
  - Exclude `{repo_prefix}.context-init/` and `{repo_prefix}AGENTS.md` when hashing `.` so generated navigation writes (`update`, `apply_summaries`, `context_submit`) never invalidate root `.` cards.
  - Merge `HEAD` `tree_entries` (skipping `object_type == "tree"`, keeping `blob` and `commit`) with `status_entries` (dropping deleted files and rename `orig_path` entries, letting `??` re-add untracked non-ignored files).
  - Hash dirty/untracked entries to match git's committed object IDs:
    - Regular files: batched `git hash-object --stdin-paths` (respecting `core.autocrlf`/`.gitattributes` clean filters).
    - Symlinks: in-process git blob SHA-1 (`blob <len>\0<read_link bytes>`), matching git `120000` objects.
    - Submodules (`160000 commit`): clean uses `tree_entries` gitlink SHA; modified in `status_entries` reads `read_head_commit_in_process(&full_path)` (dropped if deleted on disk).
  - Untracked-only new directories produce a valid SHA-256; empty or gitignored-only directories return `Ok(None)`.
  - Single-file paths keep existing working-tree/blob SHA behavior.
- **Staleness rule (`git.rs`):**
  - In `check_subsystem_staleness_cached`: if `is_hex_sha(&recorded_commit)` (non-empty valid hex), `recorded_blob` is non-empty, and `current_blob.as_deref() == Some(recorded_blob.as_str())`, short-circuit immediately to `stale = false`, `changed_files = []`, `diff_stat = ""` without running `git diff` (covering pre-commit `edit → update → check`, committed edits, and `rebase`/`amend`/GC'd recorded commits).
  - Invalid/option-like or empty `recorded_commit_sha`, empty `recorded_blob`, or `blob_mismatch` still yields `stale = true`.
- **Hand-edited card migration (`generator.rs`):**
  - In `update_with_options`: for non-pristine (hand-edited/agent) directory cards whose 40-hex `recorded_blob_sha` matches the current native git tree SHA (`root_tree_sha` or `tree_entries[repo_dir].sha`) and whose directory has no working-tree changes in `status_entries` (ignoring excluded `.context-init/` and `AGENTS.md` for `.`), restamp only `source.blob_sha` to the new 64-hex SHA-256 while preserving the card body.
- **ADR:** Recorded in [0001-working-tree-content-hash-for-card-freshness.md](../../adr/0001-working-tree-content-hash-for-card-freshness.md).

## Left to the Builder
- Exact helper factoring between `RepoGitSnapshot::blob_sha_for` and `SystemGitBackend::blob_sha`, plus safe quoting/fallback for `git hash-object --stdin-paths` on paths with special characters.
- Updating unit tests that asserted raw git tree SHAs for directories or repo-root directory lookup under `repo_prefix`, and adding end-to-end tests covering `edit → update → commit all → update` (empty diff) + `check` (not stale), pre-commit `edit → update → check`, untracked new directory, `AGENTS.md` mutation, hand-edited 40-hex card migration, and subsequent edit (updates card).
