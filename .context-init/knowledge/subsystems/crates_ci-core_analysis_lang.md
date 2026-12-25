---
directory: crates/ci-core/src/analysis/lang
source:
  kind: git
  blob_sha: f16a8ce5358f65a83189aa04a8b9357190d4df6f67b20f1ec2f042967694891e
  commit_sha: 06e894db187c7bbb63e2516d8643c12458c50c54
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

# Подсистема: Ci Core Analysis Lang (L1)

Языковые адаптеры ci-core: символы, публичные сигнатуры и сжатие кода для Rust, Python, BSL и языков со скобками; разбор метаданных `.mdo`.

> **Идентификатор:** `crates_ci-core_analysis_lang`
> **Теги:** analysis, language, rust

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `crates/ci-core/src/analysis/lang/bsl.rs` | Исходный код |
| `crates/ci-core/src/analysis/lang/mdo.rs` | Исходный код |
| `crates/ci-core/src/analysis/lang/mod.rs` | ⭐ Точка входа |
| `crates/ci-core/src/analysis/lang/python.rs` | Исходный код |

## 🔑 Ключевой контракт и экспорты
```text
pub const ELIDED_BODY: &str
pub const INLINE_ELIDED: &str
pub struct SymbolSpan
pub const WHOLE_LINES: (usize, usize)
pub trait LanguageAdapter
pub(crate) fn public_chains(spans: &[SymbolSpan]) -> Vec<String>
pub fn symbol_name(span: &SymbolSpan) -> String
pub fn adapter_for_ext(ext: &str) -> Option<&'static dyn LanguageAdapter>
pub fn adapter_for_path(path: &Path) -> Option<&'static dyn LanguageAdapter>
pub fn may_have_adapter(path: &Path) -> bool
```

## 🧪 Запуск и тестирование
```bash
rtk cargo test -p ci-core
```
