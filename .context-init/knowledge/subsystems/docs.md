---
directory: docs
source:
  kind: git
  blob_sha: 55b30440dc8b201a1f370876c18e5761772c11bc33ddf5d2786128ee13d7f3b0
  commit_sha: b69a7f785389d95ec85480955c2c763f6f83147a
generated_by:
  component: context-init
  role: llm
  model: local
freshness:
  total_entries: 30
  sampled_entries: 15
  unsampled_entries: 15
  pending_child_changes: 0
---

# Подсистема: Docs (L1)

Документация и планы для проекта context-init, включая дизайн и стратегии внедрения.

> **Идентификатор:** `docs`
> **Теги:** Rust (Cargo), docs

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `docs/superpowers/plans/2026-10-23-v0.3-step5-cli.md` | Исходный код |
| `docs/superpowers/plans/2026-10-28-complete-design-v0.3-v0.6.md` | Исходный код |
| `docs/superpowers/plans/2026-10-29-context-init-adoption-and-integrity.md` | Исходный код |
| `docs/superpowers/plans/2026-11-01-data-projects-production.md` | Исходный код |
| `docs/superpowers/plans/2026-11-02-detector-robustness-and-kmp-support.md` | Исходный код |
| `docs/superpowers/plans/2026-11-07-core-l0-compactness-splitter-and-scan-hardening.md` | Исходный код |
| `docs/superpowers/plans/2026-11-15-context-init-pack-and-sync-improvements.md` | Исходный код |
| `docs/superpowers/plans/2026-11-29-update-idempotency.md` | Исходный код |
| `docs/superpowers/plans/2026-12-24-context-init-plugin.md` | Исходный код |
| `docs/superpowers/specs/2026-11-02-detector-robustness-and-kmp-support-design.md` | Исходный код |
| `docs/superpowers/specs/2026-11-07-core-l0-compactness-splitter-and-scan-hardening-design.md` | Исходный код |
| `docs/superpowers/specs/2026-11-15-context-init-pack-and-sync-improvements-design.md` | Исходный код |
| `docs/superpowers/specs/2026-11-29-backlog-decomposition.md` | Исходный код |
| `docs/superpowers/specs/2026-11-29-symbol-graph-design.md` | Исходный код |
| `docs/superpowers/specs/2026-12-24-context-init-plugin-design.md` | Исходный код |

Показаны ключевые файлы: 15 из 30. Полный список: `context-init pack docs --toc`.

## 🔑 Ключевой контракт и экспорты
```text
pub enum EnrichOutcome
pub fn enrich_subsystems(...) -> EnrichOutcome ``` It never returns `Err`, because enrichment must not break the pipeline. The facts are built from `analysis` the same way `src/ollama.rs:36-75` does. LLM content parsed by `parse_subsystem_summaries` is merged only into ids tha...
pub struct FullDriftReport
pub has_drift: bool, pub missing_in_fs: Vec<String>, pub untracked_in_knowledge: Vec<String>, pub up_to_date_count: usize, pub git_stale: bool, pub stale_subsystems: Vec<String>, } pub fn run_check(project: &ResolvedProject) -> Result<FullDriftReport>
pub fn validate_model_override(config: &ci_core::config::Config, model_override: Option<&str>) -> Result<()>
pub fn atomic_write_str(path: &Path, content: &str) -> Result<()>
pub fn create_secure_temp_markdown(content: &str) -> Result<std::path::PathBuf>
pub fn truncate_to_boundary(text: &str, max_chars: usize) -> String
```

## 🧪 Запуск и тестирование
```bash
rtk mise run test
```
