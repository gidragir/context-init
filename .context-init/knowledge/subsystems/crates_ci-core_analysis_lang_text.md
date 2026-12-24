---
directory: crates/ci-core/src/analysis/lang/text.rs
source:
  kind: git
  blob_sha: 87d1bd55651f3c433cf64a0ed9c226fe0c1ceb5a
  commit_sha: 5ad4558e4ffae5582d67361054c80e3633c40da6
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

# Подсистема: Ci Core Analysis Lang Text (L1)

Модуль-файл `crates/ci-core/src/analysis/lang/text.rs`

> **Идентификатор:** `crates_ci-core_analysis_lang_text`
> **Теги:** Rust (Cargo), crates_ci-core_analysis_lang_text

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `crates/ci-core/src/analysis/lang/text.rs` | Исходный код |

## 🔑 Ключевой контракт и экспорты
```text
pub(crate) enum Backtick
pub(crate) struct Flavor
pub(crate) fn mask_code(source: &str, f: Flavor) -> Vec<String>
pub(crate) fn blank_comments(source: &str, f: Flavor) -> String
pub(super) fn blank(source: &str, f: Flavor, keep_literals: bool) -> String
pub(crate) struct LineRules
pub(crate) fn go_private(t: &str) -> bool
pub(crate) fn apply_options(text: &str, opts: &CompressOptions, rules: &LineRules) -> String
pub(crate) type DetectFn<'a> = &'a dyn Fn(&str, Option<&'static str>) -> Option<(&'static str, bool)>
pub(crate) struct SpanRules<'a>
```

## 🧪 Запуск и тестирование
```bash
rtk cargo test -p ci-core
```
