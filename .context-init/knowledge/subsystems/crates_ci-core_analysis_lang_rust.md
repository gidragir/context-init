---
directory: crates/ci-core/src/analysis/lang/rust.rs
source:
  kind: git
  blob_sha: 3b669b09b58fe3bab8a3045e1b8fe446cb50371c
  commit_sha: a7e9273a6dff85bf0e4b5da83ce3fbfee65bee17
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

# Подсистема: Ci Core Analysis Lang Rust (L1)

Модуль-файл `crates/ci-core/src/analysis/lang/rust.rs`

> **Идентификатор:** `crates_ci-core_analysis_lang_rust`
> **Теги:** Rust (Cargo), crates_ci-core_analysis_lang_rust

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `crates/ci-core/src/analysis/lang/rust.rs` | Исходный код |

## 🔑 Ключевой контракт и экспорты
```text
pub struct RustAdapter
pub(crate) fn extract_rust_symbol_spans(source: &str) -> Vec<SymbolSpan>
```

## 🧪 Запуск и тестирование
```bash
rtk cargo test -p ci-core
```
