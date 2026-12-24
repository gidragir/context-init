---
directory: crates/ci-core/src/analysis/lang/rust_refs.rs
source:
  kind: git
  blob_sha: 42aa9c4b0a59b7ed735729e1f1fada4d0a12cbeb
  commit_sha: 8ab457a23b0d7ed143ced99c8077196345b1dcde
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

# Подсистема: Ci Core Analysis Lang Rust Refs (L1)

Модуль-файл `crates/ci-core/src/analysis/lang/rust_refs.rs`

> **Идентификатор:** `crates_ci-core_analysis_lang_rust_refs`
> **Теги:** Rust (Cargo), crates_ci-core_analysis_lang_rust_refs

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `crates/ci-core/src/analysis/lang/rust_refs.rs` | Исходный код |

## 🔑 Ключевой контракт и экспорты
```text
pub(super) fn extract(source: &str, spans: &[SymbolSpan]) -> ExtractedReferences
```

## 🧪 Запуск и тестирование
```bash
rtk cargo test -p ci-core
```
