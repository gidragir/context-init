---
directory: crates/ci-core/src/analysis
source:
  kind: git
  blob_sha: 2d602fe72f7deb710f77dbf31e8a9a082ec137f4b2c63cadcdd8954e63bd4404
  commit_sha: 8ab457a23b0d7ed143ced99c8077196345b1dcde
generated_by:
  component: context-init
  role: update
  model: none
freshness:
  total_entries: 2
  sampled_entries: 2
  unsampled_entries: 0
  pending_child_changes: 0
---

# Подсистема: Ci Core Analysis Graph (L1)

Модуль и компоненты директории `crates/ci-core/src/analysis/graph` (2 файлов)

> **Идентификатор:** `crates_ci-core_analysis_graph`
> **Теги:** Rust (Cargo), crates_ci-core_analysis_graph

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `crates/ci-core/src/analysis/graph.rs` | Исходный код |
| `crates/ci-core/src/analysis/graph/render.rs` | Исходный код |

## 🔑 Ключевой контракт и экспорты
```text
pub struct RawImport
pub enum Step
pub enum Root
pub struct Receiver
pub enum RefTarget
pub struct UnresolvedRef
pub struct TypeFact
pub struct ExtractedReferences
pub struct SymbolNode
pub struct FileGraphData
```

## 🧪 Запуск и тестирование
```bash
rtk cargo test -p ci-core
```
