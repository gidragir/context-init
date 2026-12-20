# Content-defined freshness of the knowledge base

Context packed: crates_ci-core_analysis_generator, crates_ci-core_git, crates_ci-core_analysis, crates_ci-mcp

## Problem

In six real repositories 42–59 % of the knowledge-base files changed by commits differ only in `blob_sha`, `commit_sha` or a date. Every source edit restamps the card of its directory and of every parent, so agents get diffs where nothing changed, and parallel branches conflict on hash lines. The first attempt in this branch (commit 987bb92: `worktree_sha`, remote-based project name) treats symptoms and has confirmed defects; this plan replaces it.

## Global Constraints

- Language and tooling: Rust, existing crates; no new dependencies.
- No change to the card or index file format relative to `main` (44cdac5): an older binary must still parse every file. `worktree_sha` is removed.
- Output keys of `check --compact` (`up_to_date`, `missing`, `untracked`, `git_stale`, `format`) and of MCP `context_check` stay; scripts parse them.
- Hand-edited cards are never overwritten. Summaries that are not heuristic are never overwritten.
- TDD: each behaviour starts with a failing test.

## Invariants

1. **One truth:** `check` reports no drift if and only if `update --prune` (without LLM enrichment) would write nothing. Implement as one pure planning step (index + files to write + files to remove) used by both; `check` never has its own opinion.
2. **Quiet:** an edit that changes no rendered content (a function body, a comment, text inside a listed document) changes no byte of the knowledge base, and `check` stays OK.
3. **Idempotent:** a second `update` writes nothing, before and after commit.
4. **Location-independent:** `update` gives identical bytes in the main checkout, a linked worktree, a clone with another directory name, a fork with another remote, and with or without `rtk` on the machine.
5. **Git-scoped:** inside a repository with a commit, files Git does not track (`??`) are in neither the listing nor the verdict. Staged files count as tracked. Without Git or on an unborn `HEAD` every file counts.
6. **Explained:** when untracked files that would otherwise be listed are skipped, `update` and `check` print one line naming up to three of them and telling the agent to `git add` its own files and rerun.

## Design

- **Freshness.** A subsystem is stale when merging the fresh detection changes its persisted index entry, or when its generator-owned card differs from the render (line endings ignored). `blob_sha`/`commit_sha` stay in the frontmatter as provenance and are rewritten only together with the card body. Delete code that only served hash freshness (`restamp_card_source`, the legacy hash migration) once nothing uses it.
- **MCP flags.** `stale` in `context_get_subsystem(s)` and `context_pack` means the same as in `check`. A matching recorded hash may serve as a fast path; a mismatch must be confirmed by content. `auto_refresh` must not write when the content is current and must not loop.
- **Tracked files.** Filter at the single walk in `analysis/scope.rs`, enabled only by the pipelines that build, update or check the knowledge base. Pack, search and other live reads keep seeing the working tree.
- **Project name.** A name declared in a manifest wins (the detector must say where the name came from; do not compare strings). Otherwise the name recorded in the index wins. The remote is not consulted. Settle the name before subsystems are built, because heuristic summaries contain it.
- **Commands.** Commands that differ from the recorded ones only by the `rtk ` prefix keep the recorded form, including `test_command` of subsystems. `cli/commands.md` is covered by invariant 1; remove the separate comparison.
- **`--deep`.** Check whether a base built with `--deep` changes on a plain `update`. If it does, make the result stable.

## Tests

Add an integration test (`tests/kb_stability.rs`) that runs the real binary with no model configured and crosses:

- projects: Cargo workspace with nested modules, flat Python, Node with `package.json` scripts, docs plus `mise.toml`, nested project inside a monorepo;
- places: main checkout, linked worktree, clone with another directory name;
- changes: none, body-only edit, new public symbol, new file staged, untracked source, untracked document, deletion, rename, new `mise` task, manual revert of `cli/commands.md`, CRLF checkout, a script with `\r`.

Each case asserts invariants 1–5; body-only and untracked cases assert an empty knowledge-base diff.

Existing tests that encode hash freshness are rewritten to the new meaning, not deleted; list each one in the report with the reason.

## Docs

Rewrite the ADR 0001 amendment into a new ADR 0002 that supersedes 0001 (restore 0001 to its text on `main`, set its status to superseded). Update README, CHEATSHEET, `AGENTS.md` outside the generated section, and `.agents/skills/context-init/SKILL.md` so that they state invariants 2 and 5 and the `git add` rule, with no mention of rollback rituals or `worktree_sha`.

## Review Focus

False "fresh" verdicts, writes from read-only MCP calls, cost of `check` and MCP calls on a 77-subsystem repository (at most twice the time on `main`), lost hand edits, files from older versions.

## Done

`mise run ship` passes twice in a row with the second run writing nothing; the review by Opus has no open important findings.
