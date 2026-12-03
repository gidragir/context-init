# Skip empty `cli/commands.md` without mise tasks (#35)

## Goal
Ensure `cli/commands.md` is written only when detected `ProjectCommands` is non-empty (e.g. from `mise.toml` or project build tools), and never created (and removed if stale) when no commands exist.

## Design & Changes
1. **`crates/ci-core/src/storage.rs`**:
   - Add `ProjectCommands::is_empty(&self) -> bool` returning `true` when `build`, `test`, `lint`, `fmt`, `run` are `None` and `custom.is_empty()`.
2. **`crates/ci-core/src/analysis/detector/mise.rs`**:
   - Return `None` from `parse_mise_tasks` when `[tasks]` yields no tasks (empty table or blank keys).
3. **`crates/ci-core/src/analysis/generator.rs`**:
   - In `generate`, `update`, and `update_subsystem`: skip writing `cli/commands.md` when `analysis.commands.is_empty()`, and remove an existing `cli/commands.md` (plus empty `cli/` parent dir) on `update`, `update_subsystem`, or forced `generate`.
   - In `render_commands_markdown`: omit empty standard lifecycle table and empty quick-run `bash` block when those respective subsets are absent (e.g. `mise.toml` with custom tasks only).

## Verification (TDD)
- Unit tests in `detector/tests.rs` and `generator.rs`:
  - `mise.toml` with empty `[tasks]` returns `None`.
  - Fixture with `mise.toml` tasks writes `cli/commands.md` with those tasks.
  - Fixture without tasks skips `cli/commands.md` on `generate`, `update`, and `update_subsystem`, and removes stale `cli/commands.md` when tasks are removed.
- `rtk mise run fmt && rtk mise run lint && rtk mise run test`.
