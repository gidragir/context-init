---
directory: crates/ci-core/src/analysis/lang/brace.rs
source:
  kind: git
  blob_sha: 1f84ccd41e64255bf68227061c91d14755911dd0
  commit_sha: 5ad4558e4ffae5582d67361054c80e3633c40da6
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
pub(crate) fn cut_value(signature: &mut String, ext: &str)
```

## 🧪 Запуск и тестирование
```bash
rtk cargo test -p ci-core
```
