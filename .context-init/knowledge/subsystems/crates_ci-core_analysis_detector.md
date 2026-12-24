---
directory: crates/ci-core/src/analysis
source:
  kind: git
  blob_sha: adad3a05ad067186449a9aee6cc7a531710e5ee39642fc3f5da38b21cda0ffef
  commit_sha: 5ad4558e4ffae5582d67361054c80e3633c40da6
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

# Подсистема: Ci Core Analysis Detector (L1)

Модуль и компоненты директории `crates/ci-core/src/analysis/detector` (2 файлов)

> **Идентификатор:** `crates_ci-core_analysis_detector`
> **Теги:** Rust (Cargo), crates_ci-core_analysis_detector

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `crates/ci-core/src/analysis/detector.rs` | Исходный код |
| `crates/ci-core/src/analysis/detector/mise.rs` | Исходный код |

## 🔑 Ключевой контракт и экспорты
```text
pub(crate) const IGNORED_DIRS: &[&str]
pub const SOURCE_CODE_EXTENSIONS: &[&str]
pub const CONFIG_AND_DOC_EXTENSIONS: &[&str]
pub const CODE_EXTENSIONS: &[&str]
pub const MIN_SINGLE_FILE_SUBSYSTEM_TOKENS: usize
pub fn estimate_tokens_fast(text: &str) -> usize
pub struct AnalyzeOptions
pub fn analyze_project(root: &Path, deep: bool, with_rtk: bool) -> Result<ProjectAnalysis>
pub fn analyze_project_with(root: &Path, opts: &AnalyzeOptions) -> Result<ProjectAnalysis>
pub fn analyze_project_with_cache(root: &Path, opts: &AnalyzeOptions, metrics_cache_dir: Option<&Path>, ) -> Result<ProjectAnalysis>
```

## 🧪 Запуск и тестирование
```bash
rtk cargo test -p ci-core
```
