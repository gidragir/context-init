---
directory: reports
source:
  kind: git
  blob_sha: bb30d917abc353137d7414ad7aa6f24e3f8bbf8ff973c79399f48d13aa407d99
  commit_sha: ca5f8202b6e6981e35893000cb28bdc87897eb38
generated_by:
  component: context-init
  role: llm
  model: local
freshness:
  total_entries: 17
  sampled_entries: 15
  unsampled_entries: 2
  pending_child_changes: 0
---

# Подсистема: Reports (L1)

Отчеты и документы для проекта context-init, включая результаты исследований и анализ.

> **Идентификатор:** `reports`
> **Теги:** Rust (Cargo), reports

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `reports/BENCHMARK_REPORT.md` | Исходный код |
| `reports/adoption_probe_2026-10.md` | Исходный код |
| `reports/benchmark_latest.json` | Исходный код |
| `reports/subagents/2026-11-15-context-init-improvements-research.md` | Исходный код |
| `reports/subagents/2026-11-15-context-init-improvements-review.md` | Исходный код |
| `reports/subagents/ci-core_verification.md` | Исходный код |
| `reports/subagents/ci-llm_summary.md` | Исходный код |
| `reports/subagents/ci-llm_verification.md` | Исходный код |
| `reports/subagents/ci-mcp_summary.md` | Исходный код |
| `reports/subagents/ci-mcp_verification.md` | Исходный код |
| `reports/subagents/context-init_verification.md` | Исходный код |
| `reports/subagents/crate_split_summary.md` | Исходный код |
| `reports/subagents/step1_workspace_summary.md` | Исходный код |
| `reports/subagents/step1_workspace_verification.md` | Исходный код |
| `reports/subagents/v0.3_handoff.md` | Исходный код |

Показаны ключевые файлы: 15 из 17. Полный список: `context-init pack reports --toc`.

## 🔑 Ключевой контракт и экспорты
```text
pub enum PackStyle
pub enum PackMode
pub struct CompressOptions
pub strip_imports: bool, // Схлопывать import/use/package в `// [N imports omitted]` pub public_only: bool, // Оставлять только pub/export/public API pub exclude_tests: bool, // Вырезать #[cfg(...)] и test-модули/файлы (кроме ...
pub fn for_style(style: PackStyle) -> Self
pub trait LanguageAdapter: Send + Sync
pub fn pack_subsystem(...) -> Result<PackedSubsystems>
pub struct PackRequest<'a>
pub subsystem_id: &'a str, pub mode: PackMode, pub style: PackStyle, pub compress_opts: CompressOptions, /// Список относительных путей или glob-масок(...). pub files: &'a [String], /// Фильтр имён символов/методов дл...
pub files: Option<Vec<String>>, #[serde(...)] pub symbols: Option<Vec<String>>, #[serde(default)] pub mode: Option<String>, // "full" | "compressed" | "toc" ``` В `PackArgs` (`src/cli/pack.rs:18`): - `--files <GLOB_OR_PATH>` (repeatable / comma-separated) и алиас `--fil...
```

## 🧪 Запуск и тестирование
```bash
rtk mise run test
```
