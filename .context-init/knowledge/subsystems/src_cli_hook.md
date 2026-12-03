---
directory: src/cli/hook.rs
source:
  kind: git
  blob_sha: c0014f61ce8dec779c85a860114ccf46ab4deb9b
  commit_sha: c59f59c51a03a299b6bd29be840c7a45bee08e9e
generated_by:
  component: context-init
  role: update
  model: none
freshness:
  total_entries: 1
  sampled_entries: 1
  unsampled_entries: 0
  pending_child_changes: 0
---

# Подсистема: Cli Hook (L1)

Модуль-файл `src/cli/hook.rs`

> **Идентификатор:** `src_cli_hook`
> **Теги:** Rust (Cargo), src_cli_hook

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `src/cli/hook.rs` | Исходный код |

## 🔑 Ключевой контракт и экспорты
```text
pub struct HookArgs
pub enum HookEvent
pub struct PreToolUseArgs
pub enum HookHarness
pub fn run(args: &HookArgs) -> Result<ExitCode>
```

## 🧪 Запуск и тестирование
```bash
rtk mise run test
```
