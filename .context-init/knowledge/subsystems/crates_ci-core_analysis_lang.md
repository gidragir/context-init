---
directory: crates/ci-core/src/analysis/lang
source:
  kind: git
  blob_sha: 4bb124345f3ce2b3900d7cab580181b0e0f7684fed4c40114c02f1811cb11b21
  commit_sha: a7e9273a6dff85bf0e4b5da83ce3fbfee65bee17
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
pub struct BslAdapter
```

## 🧪 Запуск и тестирование
```bash
rtk cargo test -p ci-core
```
