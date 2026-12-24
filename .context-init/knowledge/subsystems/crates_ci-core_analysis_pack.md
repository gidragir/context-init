---
directory: crates/ci-core/src/analysis/pack.rs
source:
  kind: git
  blob_sha: 883bba1d899aa09d915d57c19c44b9f32c0ec9fa
  commit_sha: b3df252b700b323c2a3141baab5be760e1c76010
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

# Подсистема: Ci Core Analysis Pack (L1)

Модуль-файл `crates/ci-core/src/analysis/pack.rs`

> **Идентификатор:** `crates_ci-core_analysis_pack`
> **Теги:** Rust (Cargo), crates_ci-core_analysis_pack

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `crates/ci-core/src/analysis/pack.rs` | Исходный код |

## 🔑 Ключевой контракт и экспорты
```text
pub enum PackStyle
pub enum PackMode
pub struct CompressOptions
pub struct PackRequest<'a>
pub fn compress_source_with(content: &str, ext: &str, opts: &CompressOptions) -> String
pub struct PackedSubsystems
pub fn pack_subsystem(root: &Path, knowledge_dir: &Path, index: &L0Index, subsystem_id: &str, compress: bool, style: PackStyle, ) -> Result<PackedSubsystems>
pub struct FileMatcher
pub fn validate_file_patterns(patterns: &[String]) -> Result<FileMatcher>
pub(crate) fn is_safe_source(root: &Path, canonical_root: &Path, path: &str) -> bool
```

## 🧪 Запуск и тестирование
```bash
rtk cargo test -p ci-core
```
