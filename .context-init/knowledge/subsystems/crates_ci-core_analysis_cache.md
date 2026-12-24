---
directory: crates/ci-core/src/analysis/cache.rs
source:
  kind: git
  blob_sha: c14bd8e7624f6654027ea248ec2852349beaf9a3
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

# Подсистема: Ci Core Analysis Cache (L1)

Модуль-файл `crates/ci-core/src/analysis/cache.rs`

> **Идентификатор:** `crates_ci-core_analysis_cache`
> **Теги:** Rust (Cargo), crates_ci-core_analysis_cache

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `crates/ci-core/src/analysis/cache.rs` | Исходный код |

## 🔑 Ключевой контракт и экспорты
```text
pub const METRICS_CACHE_FILE: &str
pub const RACY_WINDOW_NANOS: u64
pub struct FileMetrics
pub struct CachedFileEntry
pub fn sha256_hex(bytes: &[u8]) -> String
pub fn project_hash(root: &Path) -> String
pub struct DiskMetricsCache
pub struct AnalyzedFileCache
```

## 🧪 Запуск и тестирование
```bash
rtk cargo test -p ci-core
```
