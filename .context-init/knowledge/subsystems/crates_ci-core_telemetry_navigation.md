---
directory: crates/ci-core/src/telemetry/navigation.rs
source:
  kind: git
  blob_sha: 7baaa64e1fb473048c2289abddb0c97e4d86797f
  commit_sha: 86460d97c7dbe224a9cce24252a3907c62adb391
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

# Подсистема: Ci Core Telemetry Navigation (L1)

Модуль-файл `crates/ci-core/src/telemetry/navigation.rs`

> **Идентификатор:** `crates_ci-core_telemetry_navigation`
> **Теги:** Rust (Cargo), crates_ci-core_telemetry_navigation

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `crates/ci-core/src/telemetry/navigation.rs` | Исходный код |

## 🔑 Ключевой контракт и экспорты
```text
pub const NAVIGATION_SCHEMA_VERSION: u32
pub enum NavAction
pub enum NavDecision
pub struct NavigationEvent
pub fn short_hash(s: &str) -> String
pub struct NavigationLog
pub fn render_navigation_report(events: &[NavigationEvent], full_agent_types: bool) -> String
```

## 🧪 Запуск и тестирование
```bash
rtk cargo test -p ci-core
```
