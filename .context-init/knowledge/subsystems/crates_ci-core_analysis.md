---
directory: crates/ci-core/src/analysis
source:
  kind: git
  blob_sha: 9b054c58ad15854898494405a8f8e2c26f59f1d129fcae6504f3c5bb6705aef5
  commit_sha: 2c4cb357b09bfd592fc9af8346990945b73332c1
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
pub const SHEBANG_HEAD_BYTES: usize
pub fn shebang_ext(head: &[u8]) -> Option<&'static str>
pub(crate) fn script_ext(path: &Path, head: &[u8]) -> Option<&'static str>
pub fn lang_ext_of_content(path: &Path, content: &str) -> String
pub fn lang_ext(full_path: &Path) -> Option<String>
pub fn build_deterministic(analysis: &ProjectAnalysis) -> Vec<SubsystemInfo>
```

## 🧪 Запуск и тестирование
```bash
rtk cargo test -p ci-core
```
