---
directory: tests
source:
  kind: git
  blob_sha: b80fdb5a92fd82730147a407dc7be743f663724578049b51f53af772163269b8
  commit_sha: bc1c649b9d2974efd16bc1f1ff6914fedeeaf9b3
generated_by:
  component: context-init
  role: llm
  model: local
freshness:
  total_entries: 6
  sampled_entries: 6
  unsampled_entries: 0
  pending_child_changes: 0
---

# Подсистема: Тесты (L1)

Модуль тестирования для CLI-утилиты на Rust, включающий файлы tests/cli.rs, tests/kb_stability.rs и tests/regression_benchmark.rs. Эти тесты обеспечивают проверку функциональности и стабильности утилиты.

> **Идентификатор:** `tests`
> **Теги:** Rust (Cargo), tests, tests

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `tests/cli.rs` | Исходный код |
| `tests/guard.rs` | Исходный код |
| `tests/hook.rs` | Исходный код |
| `tests/kb_stability.rs` | Исходный код |
| `tests/plugin_files.rs` | Исходный код |
| `tests/regression_benchmark.rs` | Исходный код |

## 🧪 Запуск и тестирование
```bash
rtk mise run test
```
