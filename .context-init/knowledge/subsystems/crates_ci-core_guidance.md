---
directory: crates/ci-core/src/guidance.rs
source:
  kind: git
  blob_sha: af2b55641e3ebf1b13ec20f5c7c9b2aa633af43e
  commit_sha: 26c647dec014fc4b9858920bccd8b965162d092c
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

# Подсистема: Ci Core Guidance (L1)

Модуль-файл `crates/ci-core/src/guidance.rs`

> **Идентификатор:** `crates_ci-core_guidance`
> **Теги:** Rust (Cargo), crates_ci-core_guidance

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `crates/ci-core/src/guidance.rs` | Исходный код |

## 🔑 Ключевой контракт и экспорты
```text
pub struct CommandDoc
pub const COMMANDS: &[CommandDoc]
pub fn command(name: &str) -> &'static CommandDoc
pub fn cli_line(name: &str, rtk: bool) -> String
pub fn knowledge_deny_text(rtk: bool) -> String
pub fn large_file_text(lines: usize, subsystem_id: &str, command: &str) -> String
pub fn subagent_start_text(rtk: bool) -> String
pub fn render_rule(rtk: bool) -> String
pub fn server_instructions() -> String
pub fn agents_section(map_pointer: &str) -> String
```

## 🧪 Запуск и тестирование
```bash
rtk cargo test -p ci-core
```
