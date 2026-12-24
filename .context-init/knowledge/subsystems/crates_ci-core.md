---
directory: crates/ci-core
source:
  kind: git
  blob_sha: b05113a2315cf6eaf60dafb021b61dd3ea5d559f98309339e77b5c999754434e
  commit_sha: f0f9b5a79fe252f7445b4960e4530ec7b4ecbfeb
generated_by:
  component: context-init
  role: llm
  model: local
freshness:
  total_entries: 5
  sampled_entries: 5
  unsampled_entries: 0
  pending_child_changes: 0
---

# Подсистема: Ci Core (L1)

Библиотека на Rust, предоставляющая функции для сборки информации о крейте, вычисления контрольной суммы исходного кода и подсчета токенов текста.

> **Идентификатор:** `crates_ci-core`
> **Теги:** cargo, cli, knowledge-base, rust, source-fingerprint, token-count

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `crates/ci-core/Cargo.toml` | ⭐ Точка входа |
| `crates/ci-core/build.rs` | Исходный код |
| `crates/ci-core/fingerprint.rs` | Исходный код |
| `crates/ci-core/src/lib.rs` | ⭐ Точка входа |
| `crates/ci-core/src/tokens.rs` | Исходный код |

## 🔑 Ключевой контракт и экспорты
```text
pub const VERSION: &str
pub const BUILD: &str
pub fn crate_info() -> &'static str
pub fn sources_fingerprint(dir: &Path) -> io :: Result<String>
pub fn count_tokens(text: &str) -> usize
```

## 🧪 Запуск и тестирование
```bash
rtk cargo test -p ci-core
```
