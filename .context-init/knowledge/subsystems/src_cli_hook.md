---
directory: src/cli/hook
source:
  kind: git
  blob_sha: 345c612d0ba581c9e62c2ecb715e3765e6a3682c692c9daf6205d8db6016a81f
  commit_sha: b1dfa3c7ffefe83d51d123a5e523f83efc9027f0
generated_by:
  component: context-init
  role: update
  model: none
freshness:
  total_entries: 4
  sampled_entries: 4
  unsampled_entries: 0
  pending_child_changes: 0
---

# Подсистема: Cli Hook (L1)

Подсистема `src/cli/hook` с ключевыми точками входа: src/cli/hook/mod.rs

> **Идентификатор:** `src_cli_hook`
> **Теги:** Rust (Cargo), src_cli_hook

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `src/cli/hook/event.rs` | Исходный код |
| `src/cli/hook/mod.rs` | ⭐ Точка входа |
| `src/cli/hook/shell.rs` | Исходный код |
| `src/cli/hook/target.rs` | Исходный код |

## 🔑 Ключевой контракт и экспорты
```text
pub struct HookArgs
pub enum HookEvent
pub struct EventArgs
pub struct PreToolUseArgs
pub enum HookHarness
pub fn run(args: &HookArgs) -> Result<ExitCode>
pub(super) fn extract_target_path(v: &Value) -> Option<String>
pub(super) fn extract_cwd_hint(v: &Value) -> Option<PathBuf>
pub(super) enum ShellOp
pub(super) fn parse_shell(command: &str) -> Option<Vec<ShellOp>>
```

## 🧪 Запуск и тестирование
```bash
rtk mise run test
```
