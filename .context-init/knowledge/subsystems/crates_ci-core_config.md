---
directory: crates/ci-core/src/config.rs
source:
  kind: git
  blob_sha: 5c010b8c90917880b37ad55df1bce67392319e7e
  commit_sha: 5ad4558e4ffae5582d67361054c80e3633c40da6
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

# Подсистема: Ci Core Config (L1)

Модуль-файл `crates/ci-core/src/config.rs`

> **Идентификатор:** `crates_ci-core_config`
> **Теги:** Rust (Cargo), crates_ci-core_config

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `crates/ci-core/src/config.rs` | Исходный код |

## 🔑 Ключевой контракт и экспорты
```text
pub const DEFAULT_LANGUAGE: &str
pub const DEFAULT_MAX_RESPONSE_TOKENS: usize
pub const DEFAULT_SPLIT_THRESHOLD_TOKENS: usize
pub const MIN_RESPONSE_TOKENS: usize
pub const ROLE_NONE: &str
pub struct StoragePaths
pub enum RtkMode
pub enum StorageMode
pub fn is_binary_available(bin_name: &str) -> bool
pub fn is_binary_available_in_path(bin_name: &str, path_var: Option<&OsStr>) -> bool
```

## 🧪 Запуск и тестирование
```bash
rtk cargo test -p ci-core
```
