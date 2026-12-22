---
directory: crates/ci-core/src/analysis/generator.rs
source:
  kind: git
  blob_sha: 12f9f6f7b04d2769cc3174208904ef50f420feb4
  commit_sha: ead4e9cdced3eb93c6b01aedf56f1a455429706e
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

# Подсистема: Ci Core Analysis Generator (L1)

Модуль-файл `crates/ci-core/src/analysis/generator.rs`

> **Идентификатор:** `crates_ci-core_analysis_generator`
> **Теги:** Rust (Cargo), crates_ci-core_analysis_generator

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `crates/ci-core/src/analysis/generator.rs` | Исходный код |

## 🔑 Ключевой контракт и экспорты
```text
pub struct GenerateOptions
pub type CardCache = BTreeMap<String, String>
pub fn render_subsystem_card_okf(sub: &SubsystemInfo, analysis: &ProjectAnalysis, git_source: Option<CardSource>, role: &str, model: &str, ) -> String
pub(crate) fn card_text_is_generated(text: &str, sub: &SubsystemInfo, analysis: &ProjectAnalysis, ) -> bool
pub(crate) fn commit_files(files: &[(std :: path :: PathBuf, String)]) -> Result<()>
pub fn generate(analysis: &ProjectAnalysis, subsystems: &[SubsystemInfo], knowledge_dir: &Path, opts: &GenerateOptions, ) -> Result<()>
pub fn audit(analysis: &ProjectAnalysis, knowledge_dir: &Path) -> Result<DriftReport>
pub fn audit_with_cache(analysis: &ProjectAnalysis, knowledge_dir: &Path, cards: &mut CardCache, ) -> Result<DriftReport>
pub fn newer_generator_message(index: &L0Index) -> Option<String>
pub(crate) fn version_newer(candidate: &str, running: &str) -> bool
```

## 🧪 Запуск и тестирование
```bash
rtk cargo test -p ci-core
```
