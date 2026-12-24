---
directory: crates/ci-core/src/analysis/lang/members.rs
source:
  kind: git
  blob_sha: 3c0fc2bcfbbac4f8f9c9734eca1acab6fc43ce68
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

# Подсистема: Ci Core Analysis Lang Members (L1)

Сканер объявлений, которые адаптеры не отдают отдельными символами: полей, членов интерфейсов, вариантов перечислений, констант, переменных и реэкспортов. Его читают поиск и отпечаток для `check`; `pack --toc` не читает.

> **Идентификатор:** `crates_ci-core_analysis_lang_members`
> **Теги:** analysis, members, rust

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `crates/ci-core/src/analysis/lang/members.rs` | Исходный код |

## 🔑 Ключевой контракт и экспорты
```text
pub(crate) struct Member
pub(crate) const MEMBER: &str
pub(super) const NAMESPACE: &str
pub(super) const SCRIPT_EXTENSIONS: &str
pub(super) struct Nesting
pub(crate) fn members(source: &str, ext: &str, spans: &[SymbolSpan]) -> Vec<Member>
```

## 🧪 Запуск и тестирование
```bash
rtk cargo test -p ci-core
```
