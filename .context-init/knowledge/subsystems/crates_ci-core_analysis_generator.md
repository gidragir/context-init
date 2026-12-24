---
directory: crates/ci-core/src/analysis/generator.rs
source:
  kind: git
  blob_sha: 16460f28b54356f105bb10f6c1fb173ddf98f95c
  commit_sha: 802a776483523ff1eb694b9649e0170a654c04ea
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
pub(crate) struct GitCtx
pub fn render_subsystem_card_okf(sub: &SubsystemInfo, analysis: &ProjectAnalysis, git_source: Option<CardSource>, role: &str, model: &str, ) -> String
pub(crate) fn render_card_for(sub: &SubsystemInfo, analysis: &ProjectAnalysis, role: &str, git: &GitCtx, ) -> String
pub(crate) struct CardHeader
pub(crate) enum Ownership
pub(crate) fn classify_card(disk: Option<&str>, candidates: &[(&SubsystemInfo, &ProjectAnalysis)], ) -> Ownership
pub(crate) fn commit_files(files: &[(std :: path :: PathBuf, String)]) -> Result<()>
pub fn generate(analysis: &ProjectAnalysis, subsystems: &[SubsystemInfo], knowledge_dir: &Path, opts: &GenerateOptions, ) -> Result<()>
```

## 🧪 Запуск и тестирование
```bash
rtk cargo test -p ci-core
```
