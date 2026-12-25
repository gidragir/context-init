---
directory: tests
source:
  kind: git
  blob_sha: 29f2e79ca16f9277f85f26b8d375a1f306365947b28ad674974aa933423d4c83
  commit_sha: b1dfa3c7ffefe83d51d123a5e523f83efc9027f0
generated_by:
  component: context-init
  role: llm
  model: local
freshness:
  total_entries: 4
  sampled_entries: 4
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
| `tests/regression_benchmark.rs` | Исходный код |

## 🧪 Запуск и тестирование
```bash
rtk mise run test
```
