---
directory: crates/ci-core/src/search.rs
source:
  kind: git
  blob_sha: 597c3caf5e29258bccff0c705c9149ac33655641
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

# Подсистема: Ci Core Search (L1)

Модуль-файл `crates/ci-core/src/search.rs`

> **Идентификатор:** `crates_ci-core_search`
> **Теги:** Rust (Cargo), crates_ci-core_search

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `crates/ci-core/src/search.rs` | Исходный код |

## 🔑 Ключевой контракт и экспорты
```text
pub struct SearchHit
pub trait Retriever
pub(crate) fn listed_paths(sub: &SubsystemInfo) -> impl Iterator<Item = &str>
pub struct Bm25Retriever
```

## 🧪 Запуск и тестирование
```bash
rtk cargo test -p ci-core
```
