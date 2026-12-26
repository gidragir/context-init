# Changelog

## [0.11.0](https://github.com/gidragir/context-init/compare/v0.10.1...v0.11.0) - 2026-12-26

### Fixed

- *(search)* rank exact file names and report unindexed words ([#123](https://github.com/gidragir/context-init/pull/123))
- *(detector)* index scripts without a file extension ([#120](https://github.com/gidragir/context-init/pull/120))
- *(detector)* honor scope include for hidden directories ([#119](https://github.com/gidragir/context-init/pull/119))
- *(hook)* hint on large files that have an outline ([#118](https://github.com/gidragir/context-init/pull/118))
- *(cli)* make search honor --compact ([#117](https://github.com/gidragir/context-init/pull/117))
- *(config)* skip sections of a newer version instead of failing ([#110](https://github.com/gidragir/context-init/pull/110))

### Other

- *(kb)* build the knowledge base locally ([#133](https://github.com/gidragir/context-init/pull/133))
- *(agents)* add acceptance build and search order checks
- *(kb)* keep plans and specs out of the knowledge base ([#131](https://github.com/gidragir/context-init/pull/131))
- *(config)* collect unknown sections in a set ([#122](https://github.com/gidragir/context-init/pull/122))
- *(context-init)* spec and plan for #114
- *(context-init)* spec and plan for #112
- *(context-init)* spec and plan for #111

## [0.10.1](https://github.com/gidragir/context-init/compare/v0.10.0...v0.10.1) - 2026-12-25

### Fixed

- *(hook)* stop granting permission from pre-tool-use ([#109](https://github.com/gidragir/context-init/pull/109))

## [0.10.0](https://github.com/gidragir/context-init/compare/v0.9.0...v0.10.0) - 2026-12-25

### Added

- *(plugin)* ship context-init as a plugin for claude code and antigravity ([#107](https://github.com/gidragir/context-init/pull/107))
- *(graph)* build rust symbol graph with graph cli ([#104](https://github.com/gidragir/context-init/pull/104))

### Fixed

- *(lang)* read Rust declarations that do not start a line ([#105](https://github.com/gidragir/context-init/pull/105))
- *(search)* show public fields next to functions of the same name ([#103](https://github.com/gidragir/context-init/pull/103))
- *(lang)* show public members and constants to agents ([#101](https://github.com/gidragir/context-init/pull/101))

### Other

- *(context-init)* spec and plan for #20
- *(agents)* add lessons on comparing scanners and restoring descriptions ([#106](https://github.com/gidragir/context-init/pull/106))

## [0.9.0](https://github.com/gidragir/context-init/compare/v0.8.0...v0.9.0) - 2026-12-24

### Added

- *(enrich)* list subsystems left without description ([#75](https://github.com/gidragir/context-init/pull/75))

### Fixed

- *(pack)* take paths with glob characters literally ([#100](https://github.com/gidragir/context-init/pull/100))
- *(lang)* read names of restricted-visibility items and wrapped type headers ([#99](https://github.com/gidragir/context-init/pull/99))
- *(detector)* cover subsystem files beyond the 15 most representative ([#98](https://github.com/gidragir/context-init/pull/98))
- *(config)* remove integrations mise option without effect ([#92](https://github.com/gidragir/context-init/pull/92))
- *(detector)* cover files placed directly in root src ([#91](https://github.com/gidragir/context-init/pull/91))
- *(pack)* write to stdout for output dash ([#89](https://github.com/gidragir/context-init/pull/89))
- *(update)* recover knowledge base from merge conflicts ([#77](https://github.com/gidragir/context-init/pull/77))

### Other

- *(agents)* add lessons on knowledge base merges and drift checks ([#96](https://github.com/gidragir/context-init/pull/96))
- *(release)* run required checks on release-plz pull requests ([#87](https://github.com/gidragir/context-init/pull/87))
- *(workflows)* block external and fork pull requests

## [0.8.0](https://github.com/gidragir/context-init/compare/v0.7.0...v0.8.0) - 2026-12-22

### Added

- *(config)* show value origin and warn on disabled llm ([#76](https://github.com/gidragir/context-init/pull/76))
- *(pack)* cap files output with cursor by default ([#72](https://github.com/gidragir/context-init/pull/72))
- *(task)* collapse knowledge base files in task digest ([#69](https://github.com/gidragir/context-init/pull/69))

### Fixed

- *(mcp)* reject nonexistent absolute project path ([#70](https://github.com/gidragir/context-init/pull/70))

### Other

- *(cli)* document model aliases and the deep flag in help ([#73](https://github.com/gidragir/context-init/pull/73))
- *(workflows)* fail pull requests on knowledge base drift ([#71](https://github.com/gidragir/context-init/pull/71))

## [0.7.0](https://github.com/gidragir/context-init/compare/v0.6.0...v0.7.0) - 2026-12-20

### Fixed

- *(update)* use content-defined freshness and git-tracked scope ([#65](https://github.com/gidragir/context-init/pull/65))
- *(generator)* replace only the generated section of AGENTS.md ([#62](https://github.com/gidragir/context-init/pull/62))

### Other

- *(mcp)* cover repeated update without llm calls ([#63](https://github.com/gidragir/context-init/pull/63))

## [0.6.0](https://github.com/gidragir/context-init/compare/v0.5.2...v0.6.0) - 2026-12-04

### Added

- *(agents)* point to the subsystem map instead of listing it ([#58](https://github.com/gidragir/context-init/pull/58))
- *(context-init)* add pre-tool-use hook subcommand ([#47](https://github.com/gidragir/context-init/pull/47))
- *(context-init)* list stale ids and every counter category ([#46](https://github.com/gidragir/context-init/pull/46))

### Fixed

- *(update)* leave unchanged heuristic summaries alone ([#57](https://github.com/gidragir/context-init/pull/57))
- *(context-init)* keep the command table order stable between runs ([#54](https://github.com/gidragir/context-init/pull/54))
- *(pack)* make file selection errors point to the fix ([#53](https://github.com/gidragir/context-init/pull/53))
- *(check)* report only upgrade error when generator is newer ([#52](https://github.com/gidragir/context-init/pull/52))
- *(generator)* stop emitting placeholder adr ([#38](https://github.com/gidragir/context-init/pull/38)) ([#51](https://github.com/gidragir/context-init/pull/51))
- *(context-init)* honor touch_agents_md in update ([#49](https://github.com/gidragir/context-init/pull/49))
- *(detector)* skip empty commands file without mise tasks ([#35](https://github.com/gidragir/context-init/pull/35)) ([#50](https://github.com/gidragir/context-init/pull/50))
- *(update)* keep knowledge base unchanged when sources are unchanged ([#48](https://github.com/gidragir/context-init/pull/48))
- *(update)* preserve main-only subsystem cards on prune ([#44](https://github.com/gidragir/context-init/pull/44))
- *(update)* derive project name from main checkout in git worktrees

### Other

- *(git)* ignore the local inbox of raw reports
- *(workspace)* derive smoke version from workspace manifest
- *(backlog)* add decomposition prompt and atomic task registry
- *(spec)* add P0 symbol graph design specification
- *(update)* add idempotency design spec, ADR, and implementation plan

## [0.5.2](https://github.com/gidragir/context-init/compare/v0.5.1...v0.5.2) - 2026-11-15

### Fixed

- *(llm)* box agent work package in EnrichOutcome to satisfy clippy

### Other

- make pack xml and legacy hint tests portable to windows

## [0.5.1] - 2026-11-15

### Fixed
- Simplified the ignored-filename guard in scope walking to satisfy `clippy::needless_bool` on current stable toolchains.
- Removed vendor-specific naming from the BSL project type labels so the `neutrality` CI invariant passes.
- Boxed the agent work package in `EnrichOutcome::PendingAgent` to satisfy `clippy::large_enum_variant`.

## [0.5.0] - 2026-11-15

### Added
- **Pack filtering and budgets**: file and symbol filtering, symbol spans, compress options, TOC mode, compact style and an output budget with query-hash pagination cursors for `pack` (CLI and MCP); `--repomix` is ignored when a budget is active.
- **MCP usage protocol**: server instructions advertise the context-init usage protocol.
- **Section-name extraction** for pagination from various header formats.

### Changed
- **Faster sync**: batched repo snapshot via `ls-tree` with blob SHA parity, shared git snapshot and card cache in `update`/`check`, single scope walk, one read per file per run, point refresh of stale cards and token reuse through a disk cache.
- Full refresh for layout-defined `src` and monorepo parents; snapshot paths resolve for projects nested in repo subdirectories.

### Fixed
- Multiline brace imports collapse without dangling lines; zero `line_start` in symbol spans is tolerated; unparsable diff lookups are rejected and shared across staleness checks.

## [0.4.0] - 2026-11-08

### Added
- **Core L0 Compactness Projection**: `context_get_subsystems` returns a dedicated compact `L0SubsystemSummary` (id, name, summary, tokens, file_count, parent, stale) instead of the full `SubsystemInfo` with all file lists and symbols. Eliminates MCP pagination overhead and reduces JSON response size by 80.7% (from ~41.8 KB to ~8.0 KB on 36 subsystems).
- **Pruning Support (`update --prune`)**: Added `--prune` flag to `context-init update` and `prune: true` parameter to `context_update`. Automatically cleans removed root and split subsystems from `L0_index.json`, `L0_index.md`, deleted L1 card files, and `AGENTS.md`. `check` outputs actionable hints when stale subsystems remain.
- **Batch Multi-Repo Inspection (`context_workspace`)**: Added `paths: Vec<String>` support to `context_workspace` and `--repo <PATH>` to the CLI. Displays a unified `| Repository | Branch | Dirty | KB Status | Subsystems |` table with `WorkspaceKbStatus` (`Ok`, `Drift`, `LegacyAgentsDir`, `Uninitialized`, `MissingPath`) without heavy BPE tokenization. Disambiguates identical directory basenames via parent path segments.
- **Enhanced Topology Scanning (`context_scan`)**: Extracted `file_kind.rs` classifier for Dockerfile, Kubernetes, CI/CD, lockfiles, and configs. Added statistical `Outliers` detection and clean `suggested_scope` calculation. Added `max_depth` (1..=5, default: 2) aggregation and `--include-hidden` diagnostics flag.

### Fixed
- **Subsystem ID Collision Hardening**: Truncated subsystem IDs longer than 64 characters now append a deterministic 8-hex hash suffix (`_{hash}`) to avoid collisions. Duplicate subsystem IDs are pruned during L0 generation.
- **Monorepo Container Direct Files**: Subsystem discovery preserves direct files in monorepo container directories (e.g. `packages/`, `crates/`) while properly excluding child package modules without recursive duplication.
- **AST Splitter Hardening**: Enforced 1,000 token minimum floor for single-file promo subsystems and atomic flat collections. Eliminated orphaned micro-subsystems (`mise.rs`) and test module splittings.

### Removed
- **Stow-Specific Hardcoding**: Removed host-specific dotfiles/Stow special-casing in favor of declarative `[scope].include` directory traversal with prefix-matched globbing. Legacy `.context-init.toml` files with `stow = ...` remain backward-compatible.

### Added
- Adoption and integrity hardening (v0.6+):
  - **Telemetry & Efficiency Observability**: Opt-in telemetry records operational signals and token savings comparing response tokens against raw source tokens; detects client harness (`claude-code`, `antigravity`, `terminal`) and execution channel (`mcp`, `cli`); `telemetry report` aggregates usage, savings and nested tool calls; automated issue submission via `telemetry report --submit`.
  - **L0 Index Schema v4**: Provenance tracking for subsystem summaries (`heuristic`, `manual`, `llm`, `agent`), `summary_model`, `needs_review` flag for drift review, and `generator` build stamp with backward-compatible v3-to-v4 in-memory migration.
  - **Agent Submission Lifecycle**: `context_submit` enforces single-use package tokens, confines writes strictly to the active knowledge directory, and applies agent work packages across the full knowledge base.
  - **Selective Update Enrichment**: `update` enriches only new, review-flagged, or file-drifted subsystems (`subsystems_needing_enrichment`), leaving untouched manual and agent summaries intact.
  - **Binary & Format Drift Detection**: `context-init check` detects running MCP binary obsolescence and card format drift; `mise run install` performs atomic release builds to `~/.local/bin/context-init`.
  - **Detector & Search Refinements**: AST symbol extractor skips `#[cfg(test)]` items and test fixture declarations; BM25 search ranking demotes test-only subsystems; MCP tools carry clear routing hints in tool descriptions.
  - **Subagent Adoption & Transcript Auditing**: `context-init setup` adds a dedicated `### Subagents and scripts (CLI)` guidance section to agent rules; `scripts/audit-sessions.py` audits transcript adoption across Claude Code and Antigravity sessions; `scripts/probe-adoption.sh` benchmarks harness adoption against 5 standardized probes (S5 criterion).
- v0.3 hardening: one `check` pipeline for CLI and MCP (missing index is an error, Git-stale cards count as drift), strict `--model` validation, atomic and pre-planned `setup` writes, `mise.toml` tasks, CI/release workflows, `context-audit` gate.
- v0.4: L1 cards are OpenViking OKF sidecars (YAML frontmatter with `directory`, `source` SHAs, `generated_by`, `freshness`); lazy Git staleness in `context_get_subsystem` with optional `auto_refresh`; two-phase `scan`/`init` with `.gitignore` and `[scope]` (`--include`, `--exclude`, `--ext`); `LanguageAdapter` for Rust, Python, BSL and `.os`; `.mdo` metadata subsystems and lazy L2 object cards.
- v0.5: `context_task` L1/L2 digest (`--target`) with semantic `.mdo` diff and changed methods; `context_workspace` and bare-name `project` addressing across repositories.
- v0.6: tantivy BM25 search with Russian/English stemming (`context-init search`), optional `search`-role reranking, `recall@5` gate.

### Breaking
- L1 card layout: the summary follows the H1 and cards start with YAML frontmatter. Bases written by v0.3 are not migrated by `update`; rebuild them with `context-init init --force`.

### Breaking (v0.3)
- The binary is now a thin CLI over the `ci-core`, `ci-llm` and `ci-mcp` crates. `context-init [PATH]` with top-level flags is gone; use `context-init init [PATH]`. A bare `context-init` still runs `init .`.
- Removed `--ai`, `--ollama-url` and `-m/--model <ollama model>` from `init`/`update`. Configure models in `[models.<alias>]`, then select them with the global `--model <alias>` or `--role <role>=<alias>`. Deterministic mode (no LLM) is the default.
- `--with-agents-md` is replaced by `--no-agents-md` (the AGENTS.md navigation section is on by default).
- Default storage is the repository: `init` writes the knowledge base to `<repo>/.context-init/knowledge/` (`storage = "repo"`), to be committed with the code. `storage = "central"` keeps it in `~/.local/share/context-init/projects/<id>/`.
- `L0_index.json` schema v3: `root_path`, per-file `lines` and per-subsystem `tokens` are no longer stored (sizes are computed on demand); older bases must be rebuilt with `context-init init --force`.
- Support for the legacy `.agents/knowledge` layout is removed.
- `migrate` now takes `--to repo|central` and copies the knowledge base between the two storages.
- MCP `context_init`/`context_update` take `model` instead of `ai`. `context_check` reports subsystem ids in `missing_in_fs`.

### Added (v0.3)
- `update` writes only files whose bytes change and keeps a stable order, so re-running it on an unchanged tree leaves the working tree clean.
- MCP `context_init` performs real project detection (it was a placeholder) and can hand an agent work package to the harness (`kind = "agent"`).
- MCP server reads the client's `roots/list` (D21).
- Global `--config <FILE>`.

### Security
- `context_submit` validates subsystem ids, confines writes to the knowledge directory, and rejects unknown work packages.
