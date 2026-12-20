---
directory: tests
source:
  kind: git
  blob_sha: 09a734f4fece33a1778b628799fa7ea65cb913c4f51fdc156f1d34a1687a46a7
  commit_sha: 987bb92d1a081b7b2ad5f46feb599f5a861d0e77
generated_by:
  component: context-init
  role: llm
  model: local
freshness:
  total_entries: 3
  sampled_entries: 3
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
| `tests/kb_stability.rs` | Исходный код |
| `tests/regression_benchmark.rs` | Исходный код |

## 🧪 Запуск и тестирование
```bash
rtk mise run test
```
