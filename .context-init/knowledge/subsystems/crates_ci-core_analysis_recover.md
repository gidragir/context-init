---
directory: crates/ci-core/src/analysis/recover.rs
source:
  kind: git
  blob_sha: a191e11c2af60ec936b5297cd8850e35a1ad725b
  commit_sha: 802a776483523ff1eb694b9649e0170a654c04ea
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

# Подсистема: Ci Core Analysis Recover (L1)

Модуль восстановления для утилиты context-init, который предоставляет функции для обнаружения и анализа конфликтов в базе знаний.

> **Идентификатор:** `crates_ci-core_analysis_recover`
> **Теги:** card, conflict, recover

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `crates/ci-core/src/analysis/recover.rs` | Исходный код |

## 🔑 Ключевой контракт и экспорты
```text
pub struct ConflictedBase
pub fn conflicted_cards(root: &Path, knowledge_dir: &Path) -> Vec<String>
pub(crate) fn project_file_in_conflict(root: &Path, rel: &str) -> bool
pub fn card_in_conflict(root: &Path, knowledge_dir: &Path, id: &str) -> bool
```

## 🧪 Запуск и тестирование
```bash
rtk cargo test -p ci-core
```
