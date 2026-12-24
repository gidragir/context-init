---
directory: crates/ci-core/src/analysis/graph/resolve.rs
source:
  kind: git
  blob_sha: 17e89daa595e29b4f230c11ace8dfec1108c0429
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

# Подсистема: Ci Core Analysis Graph Resolve (L1)

Модуль-файл `crates/ci-core/src/analysis/graph/resolve.rs`

> **Идентификатор:** `crates_ci-core_analysis_graph_resolve`
> **Теги:** Rust (Cargo), crates_ci-core_analysis_graph_resolve

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `crates/ci-core/src/analysis/graph/resolve.rs` | Исходный код |

## 🔑 Ключевой контракт и экспорты
```text
pub(super) fn file_data(rel_path: &str, source: &str, ext: &str, adapter: &dyn LanguageAdapter, package: Option<&str>, ) -> Option<FileGraphData>
pub(super) fn base(ty: &str) -> &str
pub(super) fn resolve<'a>(nodes: &'a [SymbolNode], files: &'a [FileGraphData], ) -> (Vec<GraphEdge>, HashMap<Meaning, usize>)
```

## 🧪 Запуск и тестирование
```bash
rtk cargo test -p ci-core
```
