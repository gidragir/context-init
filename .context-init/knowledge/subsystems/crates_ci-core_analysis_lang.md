---
directory: crates/ci-core/src/analysis/lang
source:
  kind: git
  blob_sha: 976330e4147fc957ad87720b8242963df21ada359441e84ef0e0a577cc06ba5c
  commit_sha: 5ad4558e4ffae5582d67361054c80e3633c40da6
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
| `crates/ci-core/src/analysis/lang/rust.rs` | Исходный код |

## 🔑 Ключевой контракт и экспорты
```text
pub const ELIDED_BODY: &str
pub const INLINE_ELIDED: &str
pub struct SymbolSpan
pub trait LanguageAdapter
pub(crate) fn public_chains(spans: &[SymbolSpan]) -> Vec<String>
pub fn symbol_name(span: &SymbolSpan) -> String
pub fn adapter_for_ext(ext: &str) -> Option<&'static dyn LanguageAdapter>
pub fn adapter_for_path(path: &Path) -> Option<&'static dyn LanguageAdapter>
pub struct BslAdapter
pub struct MdoObject
```

## 🧪 Запуск и тестирование
```bash
rtk cargo test -p ci-core
```
