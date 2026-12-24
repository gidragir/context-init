---
directory: crates/ci-core/src/analysis/scan.rs
source:
  kind: git
  blob_sha: d01ad46e535aad6db3b79927aa5e068941fc97fe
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

# Подсистема: Ci Core Analysis Scan (L1)

Модуль-файл `crates/ci-core/src/analysis/scan.rs`

> **Идентификатор:** `crates_ci-core_analysis_scan`
> **Теги:** Rust (Cargo), crates_ci-core_analysis_scan

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `crates/ci-core/src/analysis/scan.rs` | Исходный код |

## 🔑 Ключевой контракт и экспорты
```text
pub const KNOWN_BINARY_EXTENSIONS: &[&str]
pub(crate) const BINARY_SNIFF_BYTES: usize
pub fn is_likely_binary(path: &Path) -> bool
pub(crate) fn has_binary_extension(path: &Path) -> bool
pub(crate) fn header_is_binary(header: &[u8]) -> bool
pub struct ScanOptions
pub struct ScanOutlier
pub struct ScanStat
pub struct ScanReport
pub fn scan_project(root: &Path, scope: &ScopeConfig) -> Result<ScanReport>
```

## 🧪 Запуск и тестирование
```bash
rtk cargo test -p ci-core
```
