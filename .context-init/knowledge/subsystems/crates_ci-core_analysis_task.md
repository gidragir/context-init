---
directory: crates/ci-core/src/analysis/task.rs
source:
  kind: git
  blob_sha: fdb882030d4c2b20f999f64f8670ea2f7e09576f
  commit_sha: ead4e9cdced3eb93c6b01aedf56f1a455429706e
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

# Подсистема: Ci Core Analysis Task (L1)

Модуль задач для анализа в утилите context-init, который предоставляет функции для построения сводок задач на основе переданных параметров.

> **Идентификатор:** `crates_ci-core_analysis_task`
> **Теги:** Rust (Cargo), crates_ci-core_analysis_task

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `crates/ci-core/src/analysis/task.rs` | Исходный код |

## 🔑 Ключевой контракт и экспорты
```text
pub struct TaskDigestRequest<'a>
pub fn build_task_digest(root: &Path, git: &dyn GitBackend, index: Option<&L0Index>, req: &TaskDigestRequest, ) -> Result<String>
```

## 🧪 Запуск и тестирование
```bash
rtk cargo test -p ci-core
```
