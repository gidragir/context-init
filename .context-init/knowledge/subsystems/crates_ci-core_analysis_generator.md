---
directory: crates/ci-core/src/analysis/generator.rs
source:
  kind: git
  blob_sha: 6e8a2a0310e7e128b3ac5e4dc9030ef3b41d2e49
  commit_sha: 987bb92d1a081b7b2ad5f46feb599f5a861d0e77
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
pub fn generate(analysis: &ProjectAnalysis, subsystems: &[SubsystemInfo], knowledge_dir: &Path, opts: &GenerateOptions, ) -> Result<()>
pub fn audit(analysis: &ProjectAnalysis, knowledge_dir: &Path) -> Result<DriftReport>
pub fn audit_with_cache(analysis: &ProjectAnalysis, knowledge_dir: &Path, cards: &mut CardCache, ) -> Result<DriftReport>
pub fn newer_generator_message(index: &L0Index) -> Option<String>
pub struct UpdateStats
pub struct UpdateReport
pub fn update(analysis: &ProjectAnalysis, new_subsystems: &[SubsystemInfo], knowledge_dir: &Path, agents_md: Option<StorageMode>, ) -> Result<(usize, usize)>
```

## 🧪 Запуск и тестирование
```bash
rtk cargo test -p ci-core
```
