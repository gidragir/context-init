---
directory: crates/ci-core/src/analysis
source:
  kind: git
  blob_sha: 459bb63fcfddab0aca3cf7a4f949b299538ca09515d47060ee68b307166aebac
  commit_sha: 802a776483523ff1eb694b9649e0170a654c04ea
generated_by:
  component: context-init
  role: llm
  model: local
freshness:
  total_entries: 6
  sampled_entries: 6
  unsampled_entries: 0
  pending_child_changes: 0
---

# Подсистема: Ci Core Analysis (L1)

Модуль анализа для утилиты context-init, который включает в себя функции для определения типа файла, построения детерминированного анализа проекта и предварительной загрузки токенов BPE.

> **Идентификатор:** `crates_ci-core_analysis`
> **Теги:** analysis, file-kind, task, types

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `crates/ci-core/src/analysis/file_kind.rs` | Исходный код |
| `crates/ci-core/src/analysis/mod.rs` | ⭐ Точка входа |
| `crates/ci-core/src/analysis/subsystems.rs` | Исходный код |
| `crates/ci-core/src/analysis/task.rs` | Исходный код |
| `crates/ci-core/src/analysis/types.rs` | Исходный код |
| `crates/ci-core/src/analysis/workspace.rs` | Исходный код |

## 🔑 Ключевой контракт и экспорты
```text
pub const REPO_KNOWLEDGE_DIR: &str = ".context-init/knowledge"
pub fn resolve_knowledge_dir(root: &Path, mode: StorageMode, central_kb: &Path) -> PathBuf
pub fn canonical_file_ext(rel_path: &str) -> Option<String>
pub fn build_deterministic(analysis: &ProjectAnalysis) -> Vec<SubsystemInfo>
pub fn prefetch_bpe_tokens(cache: &AnalyzedFileCache, paths: &[&str])
pub fn subsystem_tokens_cached(cache: &AnalyzedFileCache, sub: &SubsystemInfo) -> usize
pub(crate) const GENERATED_SUMMARY_PREFIXES: [&str; 6] = ["Основная логика и компоненты проекта", "Тесты для `", "Тесты проекта", "Подсистема `", "Модуль и компоненты директории `", "Модуль-файл `", ]
pub fn subsystem_tokens(root_dir: &Path, sub: &SubsystemInfo) -> usize
pub struct TaskDigestRequest<'a>
pub fn build_task_digest(root: &Path, git: &dyn GitBackend, index: Option<&L0Index>, req: &TaskDigestRequest, ) -> Result<String>
```

## 🧪 Запуск и тестирование
```bash
rtk cargo test -p ci-core
```
