---
directory: src/cli/hook
source:
  kind: git
  blob_sha: e53e1e92440b881dcdb6c6008aba4007538d7b52a1567d6df6071fc4ec15095c
  commit_sha: bc1c649b9d2974efd16bc1f1ff6914fedeeaf9b3
generated_by:
  component: context-init
  role: update
  model: none
freshness:
  total_entries: 5
  sampled_entries: 5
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
| `src/cli/hook/guard.rs` | Исходный код |
| `src/cli/hook/mod.rs` | ⭐ Точка входа |
| `src/cli/hook/record.rs` | Исходный код |
| `src/cli/hook/target.rs` | Исходный код |

## 🔑 Ключевой контракт и экспорты
```text
pub struct HookArgs
pub enum HookEvent
pub struct EventArgs
pub struct PreToolUseArgs
pub enum HookHarness
pub fn run(args: &HookArgs) -> Result<ExitCode>
pub(super) enum Agent
pub(super) enum AgentRole
pub(super) enum ToolAction
pub(super) struct ToolEvent
```

## 🧪 Запуск и тестирование
```bash
rtk mise run test
```
