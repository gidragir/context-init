---
status: accepted
---

# Working-Tree Content Hash as Source of Truth for Card Freshness

When a developer edits source files, runs `context-init update`, and commits both the sources and `.context-init/knowledge/` in a single commit, the card's `source.commit_sha` inevitably records the parent commit (`HEAD` before the commit). We decided to compute directory `source.blob_sha` as a deterministic SHA-256 hash of working-tree `(path, blob_sha)` entries built over `RepoGitSnapshot` (scoped by `repo_prefix`, with `--untracked-files=all`, excluding `.context-init/` and root `AGENTS.md` for `.`), and to short-circuit `check_subsystem_staleness_cached` to `stale = false` (`changed_files = []`, skipping `git diff`) whenever `recorded_commit_sha` is a non-empty valid hex SHA and non-empty `recorded_blob_sha == current_blob_sha`. This keeps `edit → update → check`, `edit → update → commit → update/check`, new untracked directories, and `rebase`/`amend` workflows clean without fragile index manipulation.

## Considered Options

- **Working-tree SHA-256 over `RepoGitSnapshot` (chosen):** Combines `RepoGitSnapshot::tree_entries` (leaf `blob` and submodule `commit` entries, skipping `tree`) with `status_entries` (`--untracked-files=all`, removing deleted/rename-origin entries, hashing dirty/untracked regular files via batched `git hash-object --stdin-paths`, symlinks via in-process `read_link` git blob SHA-1, and dirty submodules via `read_head_commit_in_process`) into a sorted `<path>:<sha>\n` SHA-256 digest. Reuses the single snapshot, scopes nested monorepo projects by `repo_prefix`, excludes `.context-init/` and root `AGENTS.md` for `.`, and avoids spawning a temporary git index.
- **Native git tree SHA via temporary `GIT_INDEX_FILE` / manual git tree serialization (rejected):** Preserves 40-char git tree SHAs for clean subdirectories, but requires replicating git tree sorting/file-mode/symlink/submodule semantics or mutating a temporary index, and still requires special-casing `.` to exclude `.context-init/` and `AGENTS.md`.

## Consequences

- Directory `source.blob_sha` changes from a 40-hex git tree SHA to a 64-hex SHA-256 digest; generator-owned directory cards refresh once on the first `update`, and clean hand-edited directory cards whose 40-hex `blob_sha` matches the current native git tree SHA have only `source.blob_sha` transparently restamped in `update` without touching their body.
- `source.commit_sha` remains a required non-empty hex SHA for provenance and `diff_stat` when content diverges, but no longer triggers false staleness or unnecessary `git diff` calls when `blob_sha` matches.
- Directory hashing in nested monorepo projects (`repo_prefix != ""`) scopes to the project subtree instead of the enclosing git repository root.
- `ProjectCommands.custom` and `MiseTasks.custom` use `BTreeMap` instead of `HashMap` so `L0_index.json` and `cli/commands.md` stay byte-identical across runs.

## Amendment: untracked files get their own hash (2026-12-20)

Hashing untracked files into the only `source.blob_sha` made a committed card stale in every checkout that lacked them: a foreign draft in `docs/` was enough, and agents worked around it by running `update` in a clean clone and copying cards back. Git cannot tell a draft from a file about to be added, so both answers are recorded:

- `source.blob_sha` excludes untracked (`??`) files; `source.worktree_sha` includes them and is written only when it differs.
- A card is fresh when the current working-tree hash equals either one. Drafts stay harmless in other checkouts, and `edit → update → commit` stays clean for a new file that was still untracked during `update`.
- Remaining gap: a draft and a new, not yet added file under the same directory. `git add` the new file before `update`.
- Older binaries reject the unknown `worktree_sha` key; the "generator is newer" check tells them to upgrade.
