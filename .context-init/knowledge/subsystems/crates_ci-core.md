---
directory: crates/ci-core
source:
  kind: git
  blob_sha: 4e51285e8ea2601e57de90ed14df984e363951b5957ea0c17899213352bb6413
  commit_sha: b1dfa3c7ffefe83d51d123a5e523f83efc9027f0
generated_by:
  component: context-init
  role: update
  model: none
freshness:
  total_entries: 6
  sampled_entries: 6
  unsampled_entries: 0
  pending_child_changes: 0
---

# Подсистема: Ci Core (L1)

Подсистема `crates/ci-core` с ключевыми точками входа: crates/ci-core/Cargo.toml, crates/ci-core/src/lib.rs

> **Идентификатор:** `crates_ci-core`
> **Теги:** Rust (Cargo), crates_ci-core

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `crates/ci-core/Cargo.toml` | ⭐ Точка входа |
| `crates/ci-core/build.rs` | Исходный код |
| `crates/ci-core/fingerprint.rs` | Исходный код |
| `crates/ci-core/src/guidance.rs` | Исходный код |
| `crates/ci-core/src/lib.rs` | ⭐ Точка входа |
| `crates/ci-core/src/tokens.rs` | Исходный код |

## 🔑 Ключевой контракт и экспорты
```text
pub const VERSION: &str
pub const BUILD: &str
pub fn crate_info() -> &'static str
pub(crate) fn sources_fingerprint(dir: &Path) -> io :: Result<String>
pub struct CommandDoc
pub const COMMANDS: &[CommandDoc]
pub fn command(name: &str) -> &'static CommandDoc
pub fn cli_line(name: &str, rtk: bool) -> String
pub fn knowledge_deny_text(rtk: bool) -> String
pub fn large_file_text(lines: usize, subsystem_id: &str, command: &str) -> String
```

## 🧪 Запуск и тестирование
```bash
rtk cargo test -p ci-core
```
