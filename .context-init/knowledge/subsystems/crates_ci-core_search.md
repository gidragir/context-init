---
directory: crates/ci-core/src/search.rs
source:
  kind: git
  blob_sha: 4e02daaed8406fea5d22e2ec10fbb5a27824d271
  commit_sha: 58bf396c02b3aef75ee9bdb3303c7119dec881ff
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
pub struct Bm25Retriever
```

## 🧪 Запуск и тестирование
```bash
rtk cargo test -p ci-core
```
