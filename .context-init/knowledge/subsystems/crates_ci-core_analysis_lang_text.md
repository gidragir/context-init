---
directory: crates/ci-core/src/analysis/lang/text.rs
source:
  kind: git
  blob_sha: 31306b592ec56095dda503c31d4a6156bbbe3f06
  commit_sha: ca5f8202b6e6981e35893000cb28bdc87897eb38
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
pub(crate) struct LineRules
pub(crate) fn go_private(t: &str) -> bool
pub(crate) fn apply_options(text: &str, opts: &CompressOptions, rules: &LineRules) -> String
pub(crate) type DetectFn<'a> = &'a dyn Fn(&str, Option<&'static str>) -> Option<(&'static str, bool)>
pub(crate) struct SpanRules<'a>
pub(crate) fn is_assign(chars: &[char], k: usize) -> bool
```

## 🧪 Запуск и тестирование
```bash
rtk cargo test -p ci-core
```
