---
directory: crates/ci-mcp/src/pipeline.rs
source:
  kind: git
  blob_sha: 240db91d28e9327eb2620dc24b6033562048ebea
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

# Подсистема: Ci Mcp Pipeline (L1)

Модуль-файл `crates/ci-mcp/src/pipeline.rs`

> **Идентификатор:** `crates_ci-mcp_pipeline`
> **Теги:** Rust (Cargo), crates_ci-mcp_pipeline

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `crates/ci-mcp/src/pipeline.rs` | Исходный код |

## 🔑 Ключевой контракт и экспорты
```text
pub struct PipelineOptions<'a>
pub struct PipelineOutcome
pub fn run_init(project: &ResolvedProject, router: &RoleRouter, opts: &PipelineOptions, ) -> Result<PipelineOutcome>
pub fn run_update(project: &ResolvedProject, router: &RoleRouter, opts: &PipelineOptions, ) -> Result<PipelineOutcome>
pub struct ProjectPlan
pub fn plan_project(project: &ResolvedProject, existing: &L0Index, deep: bool, prune: bool, agents_md: Option<StorageMode>, ) -> Result<ProjectPlan>
pub struct FullDriftReport
pub fn run_check(project: &ResolvedProject) -> Result<FullDriftReport>
pub fn stale_subsystem_ids(project: &ResolvedProject) -> Result<BTreeSet<String>>
pub fn validate_model_override(config: &Config, model_override: Option<&str>) -> Result<()>
```

## 🧪 Запуск и тестирование
```bash
rtk cargo test -p ci-mcp
```
