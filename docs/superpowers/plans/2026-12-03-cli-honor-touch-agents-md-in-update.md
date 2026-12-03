# Honor `touch_agents_md` in CLI `update` Implementation Plan

Context packed: `src_cli`, `crates_ci-core_analysis_generator`

**Issue:** `gidragir/context-init#21` (T-38 / C-36)

**Goal:** Ensure `context-init update` honors `project.config.touch_agents_md` (default `false`), leaving root `AGENTS.md` untouched byte-for-byte when `touch_agents_md = false` and still respecting `--no-agents-md` when `touch_agents_md = true`.

**Design:**
- `crates/ci-core/src/analysis/generator.rs` (`update_with_report`, `generate`, `apply_summaries`) and `crates/ci-mcp/src/pipeline.rs` (`run_update`) already skip touching `AGENTS.md` whenever `agents_md: Option<StorageMode>` is `None` (`with_agents_md = false`).
- `crates/ci-mcp/src/handlers.rs::update` already sets `with_agents_md: project.config.touch_agents_md`, whereas `src/cli/init_update.rs::run_update` passes `with_agents_md: !args.no_agents_md` and ignores `project.config.touch_agents_md`.
- Fix `src/cli/init_update.rs::run_update` to set `with_agents_md: project.config.touch_agents_md && !args.no_agents_md`. Keep `run_init` unchanged (`!args.no_agents_md`), matching MCP `context_init` (`params.with_agents_md.unwrap_or(true)`).
- Update `tests/cli.rs` (`check_prune_main_only_sources`, which previously relied on `update --prune` rewriting `AGENTS.md` without setting `touch_agents_md = true`) and add dedicated CLI integration tests for `touch_agents_md = false` (byte-for-byte preservation) and `touch_agents_md = true` (with and without `--no-agents-md`).

## Tasks

- [ ] **Task 1 (TDD Red):** Add integration tests in `tests/cli.rs` asserting `AGENTS.md` is byte-for-byte unchanged after `context-init update` when `touch_agents_md = false` (default and explicit config, with structural changes / `--prune`), and updated when `touch_agents_md = true` (unless `--no-agents-md`). Run targeted `tests/cli.rs` tests and verify failure on `touch_agents_md = false`.
- [ ] **Task 2 (Green):** Update `src/cli/init_update.rs::run_update` to use `with_agents_md: project.config.touch_agents_md && !args.no_agents_md`, update `check_prune_main_only_sources` in `tests/cli.rs` to set `touch_agents_md = true`, and re-run targeted tests.
- [ ] **Task 3 (Verify & Simplify):** Run `rtk mise run fmt`, `rtk mise run lint`, `rtk mise run test`; review diff for simplicity; run `rtk cargo run -- check . --compact`; open PR with `rtk task pr`.
