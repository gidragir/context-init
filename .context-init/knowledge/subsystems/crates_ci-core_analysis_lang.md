---
directory: crates/ci-core/src/analysis/lang
source:
  kind: git
  blob_sha: cb759765d6c9579d803fc3340b1d3ab07b9b6c79367f8c786ea920509148e9ce
  commit_sha: ca5f8202b6e6981e35893000cb28bdc87897eb38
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

# Подсистема: Ci Core Analysis Lang (L1)

Модуль языковых адаптеров для анализа кода в ci-core, включая Rust, Python и другие.

> **Идентификатор:** `crates_ci-core_analysis_lang`
> **Теги:** Rust (Cargo), crates_ci-core_analysis_lang

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `crates/ci-core/src/analysis/lang/bsl.rs` | Исходный код |
| `crates/ci-core/src/analysis/lang/mod.rs` | ⭐ Точка входа |
| `crates/ci-core/src/analysis/lang/python.rs` | Исходный код |
| `crates/ci-core/src/analysis/lang/rust.rs` | Исходный код |
| `crates/ci-core/src/analysis/lang/values.rs` | Исходный код |

## 🔑 Ключевой контракт и экспорты
```text
pub const ELIDED_BODY: &str = "⋮----"
pub const INLINE_ELIDED: &str = "⋮"
pub struct SymbolSpan
pub trait LanguageAdapter
pub(crate) fn public_chains(spans: &[SymbolSpan]) -> Vec<String>
pub fn symbol_name(span: &SymbolSpan) -> String
pub fn adapter_for_ext(ext: &str) -> Option<&'static dyn LanguageAdapter>
pub fn adapter_for_path(path: &Path) -> Option<&'static dyn LanguageAdapter>
pub struct BslAdapter
pub struct PythonAdapter
```

## 🧪 Запуск и тестирование
```bash
rtk cargo test -p ci-core
```
