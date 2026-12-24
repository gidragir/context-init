---
directory: crates/ci-core/src/analysis/lang/brace.rs
source:
  kind: git
  blob_sha: 6cbdee35dd9348649774cf35c3009e1c798895ad
  commit_sha: ca5f8202b6e6981e35893000cb28bdc87897eb38
generated_by:
  component: context-init
  role: llm
  model: local
freshness:
  total_entries: 1
  sampled_entries: 1
  unsampled_entries: 0
  pending_child_changes: 0
---

# Подсистема: Ci Core Analysis Lang Brace (L1)

Адаптер языков со скобочным синтаксисом: TypeScript, JavaScript, Java, C#, Go.

> **Идентификатор:** `crates_ci-core_analysis_lang_brace`
> **Теги:** Rust (Cargo), crates_ci-core_analysis_lang_brace

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `crates/ci-core/src/analysis/lang/brace.rs` | Исходный код |

## 🔑 Ключевой контракт и экспорты
```text
pub struct BraceLangAdapter
```

## 🧪 Запуск и тестирование
```bash
rtk cargo test -p ci-core
```
