---
directory: crates/ci-core/src/analysis
source:
  kind: git
  blob_sha: adad3a05ad067186449a9aee6cc7a531710e5ee39642fc3f5da38b21cda0ffef
  commit_sha: 5ad4558e4ffae5582d67361054c80e3633c40da6
generated_by:
  component: context-init
  role: llm
  model: local
freshness:
  total_entries: 5
  sampled_entries: 5
  unsampled_entries: 0
  pending_child_changes: 0
---

# Подсистема: Ci Core Analysis (L1)

Модуль анализа для утилиты context-init, который включает в себя функции для определения типа файла, построения детерминированного анализа проекта и предварительной загрузки токенов BPE.

> **Идентификатор:** `crates_ci-core_analysis`
> **Теги:** analysis, file-kind, knowledge-base, rust, task, types

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `crates/ci-core/src/analysis/file_kind.rs` | Исходный код |
| `crates/ci-core/src/analysis/mod.rs` | ⭐ Точка входа |
| `crates/ci-core/src/analysis/subsystems.rs` | Исходный код |
| `crates/ci-core/src/analysis/types.rs` | Исходный код |
| `crates/ci-core/src/analysis/workspace.rs` | Исходный код |

## 🔑 Ключевой контракт и экспорты
```text
pub const REPO_KNOWLEDGE_DIR: &str
pub fn repo_knowledge_subpath(norm: &str) -> Option<&str>
pub fn resolve_knowledge_dir(root: &Path, mode: StorageMode, central_kb: &Path) -> PathBuf
pub fn canonical_file_ext(rel_path: &str) -> Option<String>
pub fn build_deterministic(analysis: &ProjectAnalysis) -> Vec<SubsystemInfo>
pub fn prefetch_bpe_tokens(cache: &AnalyzedFileCache, paths: &[&str])
pub fn subsystem_tokens_cached(cache: &AnalyzedFileCache, sub: &SubsystemInfo) -> usize
pub(crate) const GENERATED_SUMMARY_PREFIXES: [&str; 6]
pub fn subsystem_tokens(root_dir: &Path, sub: &SubsystemInfo) -> usize
pub struct DiscoveredModule
```

## 🧪 Запуск и тестирование
```bash
rtk cargo test -p ci-core
```
