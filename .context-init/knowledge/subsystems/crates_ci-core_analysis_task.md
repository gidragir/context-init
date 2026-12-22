---
directory: crates/ci-core/src/analysis/task.rs
source:
  kind: git
  blob_sha: 3ce6ad2c03544334e8929ad345533b1a23a95760
  commit_sha: b1883a4d81549410eff94eb5330460eed5071f1f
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

Модуль для построения дайджеста задачи, используя данные проекта, Git-загрузчик и индекс L0. Включает в себя структуру запроса для сбора информации о задаче.

> **Идентификатор:** `crates_ci-core_analysis_task`
> **Теги:** digest, rust, task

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
