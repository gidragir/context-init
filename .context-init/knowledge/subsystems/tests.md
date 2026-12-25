---
directory: tests
source:
  kind: git
  blob_sha: 734a536ecdecdd03a4483e0dc8055c4975419a7be3ab01dfbdf1aa259977c602
  commit_sha: 545a41d1ef5e67f4373d62e436330dd6847e675b
generated_by:
  component: context-init
  role: llm
  model: local
freshness:
  total_entries: 5
  sampled_entries: 5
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
| `tests/hook.rs` | Исходный код |
| `tests/kb_stability.rs` | Исходный код |
| `tests/plugin_files.rs` | Исходный код |
| `tests/regression_benchmark.rs` | Исходный код |

## 🧪 Запуск и тестирование
```bash
rtk mise run test
```
