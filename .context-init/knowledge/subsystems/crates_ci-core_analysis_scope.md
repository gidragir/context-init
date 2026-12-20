---
directory: crates/ci-core/src/analysis/scope.rs
source:
  kind: git
  blob_sha: fb6b714ed58d68f95510ebd21aabcf0dedfc0692
  commit_sha: 987bb92d1a081b7b2ad5f46feb599f5a861d0e77
generated_by:
  component: context-init
  role: llm
  model: local
freshness:
  total_entries: 1
  sampled_entries: 1
  unsampled_entries: 0
  pending_child_changes: 0
---

# Подсистема: Ci Core Analysis Scope (L1)

Модуль определения области анализа проекта, который игнорирует определенные директории и файлы, чтобы улучшить точность анализа.

> **Идентификатор:** `crates_ci-core_analysis_scope`
> **Теги:** Rust (Cargo), crates_ci-core_analysis_scope

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `crates/ci-core/src/analysis/scope.rs` | Исходный код |

## 🔑 Ключевой контракт и экспорты
```text
pub const ALWAYS_IGNORED_RUNTIME_DIRS: &[&str] = &[".git", ".context-init", "node_modules", "target", ".venv", "venv", ".cache", ".worktrees", ".claude/worktrees", ]
pub const IGNORED_LOCK_AND_ARTIFACT_FILES: &[&str] = &["Cargo.lock", "pnpm-lock.yaml", "package-lock.json", "yarn.lock", "bun.lock", "bun.lockb", "uv.lock", "poetry.lock", "Pipfile.lock", "composer.lock", "Gemfile.lock", "flake.lock", "skills-lock.json", "lazy-lock.json", ]
pub const IGNORED_FILE_SUFFIXES: &[&str] = &[".tsbuildinfo", ".min.js", ".min.css", ".bundle.js", ".js.map", ".css.map", ".d.ts.map", ]
pub fn is_ignored_filename(name: &str) -> bool
pub(crate) fn include_allows_dir_traversal(rel_dir: &str, patterns: &[String]) -> bool
pub fn validate_scope(scope: &ScopeConfig) -> Result<()>
pub struct TrackedFiles
pub struct ScopeFilter
```

## 🧪 Запуск и тестирование
```bash
rtk cargo test -p ci-core
```
