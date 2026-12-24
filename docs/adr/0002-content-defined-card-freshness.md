---
status: accepted
---

# Content-Defined Card Freshness and Git-Scoped Knowledge Base

Supersedes [0001-working-tree-content-hash-for-card-freshness.md](0001-working-tree-content-hash-for-card-freshness.md).

Hash-based freshness (ADR 0001) restamped a directory card and every parent whenever any byte in the subtree changed—even a comment, a function body, or a foreign draft in the working tree. Across six real repositories 42–59% of committed knowledge-base diffs carried only hash, commit SHA, or date churn, and an intermediate `worktree_sha` amendment broke older binaries that do not accept unknown frontmatter keys.

We decided that freshness is content-defined and planned by one pure step shared by `check` and `update`:

1. **One truth:** `check` reports drift if and only if `update --prune` (without LLM enrichment) would write or remove a file. Both use the same planning step (`plan_update`). An unresolved merge conflict that `update` leaves to a person is also reported by `check`.
2. **Quiet diffs:** A subsystem is stale only when merging fresh detection changes its persisted index entry or when its generator-owned card differs from the rendered output (ignoring line endings). `source.blob_sha` and `source.commit_sha` stay in frontmatter strictly as provenance and are rewritten only together with the card body.
3. **Git-scoped:** Inside a Git repository with at least one commit, untracked (`??`) files are excluded from knowledge-base generation and drift checks; staged files count as tracked. When untracked files that would otherwise be listed are skipped, `update` and `check` print one line naming up to three of them and reminding the agent to `git add` its own files and rerun. Outside Git or on an unborn `HEAD`, all files count.
4. **Location-independent:** Output is byte-identical across main checkout, linked worktree, clone with another directory name, fork with another remote, and with or without `rtk` on `PATH`. Project name prefers manifest declaration, then the name recorded in the index (never the Git remote). Commands differing from recorded ones only by an `rtk ` prefix keep the recorded form.
5. **No format break:** No new frontmatter or index fields are added relative to `v0.6.0` (`worktree_sha` is removed).

## Considered Options

- **Dual hash (`source.blob_sha` + `source.worktree_sha`) (rejected):** Left body/comment edits noisy, kept parent restamping, and broke older binaries rejecting unknown frontmatter keys.
- **Content-defined freshness with Git-tracked scope (chosen):** Eliminates hash-only churn, prevents cross-clone drift from foreign drafts, unifies `check` and `update`, and preserves full format compatibility with older binaries.

## Consequences

- Editing a function body, a comment, or prose inside an already-listed document produces an empty knowledge-base diff and `check` stays OK.
- Foreign untracked drafts do not leak into the knowledge base or trigger drift. New files intended for the commit must be staged with `git add` before running `update`.
- `restamp_card_source` and the legacy 40-hex hash migration are no longer needed and are removed.
- Hand-edited cards and non-heuristic summaries are never overwritten.
