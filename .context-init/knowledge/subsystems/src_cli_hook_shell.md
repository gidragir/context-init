---
directory: src/cli/hook/shell.rs
source:
  kind: git
  blob_sha: 63927eefd88ecdd96c6a203be538c7719c07de6e
  commit_sha: bc1c649b9d2974efd16bc1f1ff6914fedeeaf9b3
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

# Подсистема: Cli Hook Shell (L1)

Модуль-файл `src/cli/hook/shell.rs`

> **Идентификатор:** `src_cli_hook_shell`
> **Теги:** Rust (Cargo), src_cli_hook_shell

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `src/cli/hook/shell.rs` | Исходный код |

## 🔑 Ключевой контракт и экспорты
```text
pub(super) enum ShellOp
pub(super) fn parse_shell(command: &str) -> Option<Vec<ShellOp>>
```

## 🧪 Запуск и тестирование
```bash
rtk mise run test
```
