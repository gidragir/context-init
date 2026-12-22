---
directory: crates/ci-core/src/analysis
source:
  kind: git
  blob_sha: faf7601e76b7119b680b22f74a542a0202772a496bd72cc7b953740079b607f0
  commit_sha: b1883a4d81549410eff94eb5330460eed5071f1f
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

Модуль анализа проекта для автоматической инициализации и поддержания базы знаний. Включает в себя определение типов файлов, построение детерминированного списка подсистем и работу с хранилищем знаний.

> **Идентификатор:** `crates_ci-core_analysis`
> **Теги:** analysis, knowledge-base, rust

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
pub const REPO_KNOWLEDGE_DIR: &str = ".context-init/knowledge"
pub fn repo_knowledge_subpath(norm: &str) -> Option<&str>
pub fn resolve_knowledge_dir(root: &Path, mode: StorageMode, central_kb: &Path) -> PathBuf
pub fn canonical_file_ext(rel_path: &str) -> Option<String>
pub fn build_deterministic(analysis: &ProjectAnalysis) -> Vec<SubsystemInfo>
pub fn prefetch_bpe_tokens(cache: &AnalyzedFileCache, paths: &[&str])
pub fn subsystem_tokens_cached(cache: &AnalyzedFileCache, sub: &SubsystemInfo) -> usize
pub(crate) const GENERATED_SUMMARY_PREFIXES: [&str; 6] = ["Основная логика и компоненты проекта", "Тесты для `", "Тесты проекта", "Подсистема `", "Модуль и компоненты директории `", "Модуль-файл `", ]
pub fn subsystem_tokens(root_dir: &Path, sub: &SubsystemInfo) -> usize
pub struct DiscoveredModule
```

## 🧪 Запуск и тестирование
```bash
rtk cargo test -p ci-core
```
