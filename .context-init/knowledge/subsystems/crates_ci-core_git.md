---
directory: crates/ci-core/src/git.rs
source:
  kind: git
  blob_sha: b216366d738ca0fa0a743929ad6851c80d28ad53
  commit_sha: c59f59c51a03a299b6bd29be840c7a45bee08e9e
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

# Подсистема: Ci Core Git (L1)

Модуль-файл `crates/ci-core/src/git.rs`

> **Идентификатор:** `crates_ci-core_git`
> **Теги:** Rust (Cargo), crates_ci-core_git

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `crates/ci-core/src/git.rs` | Исходный код |

## 🔑 Ключевой контракт и экспорты
```text
pub struct GitStatusEntry
pub struct GitTreeEntry
pub type DiffNameCache = BTreeMap<String, Option<Vec<String>>>
pub struct RepoGitSnapshot
pub fn snapshot_paths_tree_sha(backend: &dyn GitBackend, repo_root: &Path, snapshot: &RepoGitSnapshot, paths: &[String], ) -> Result<String>
pub struct StalenessReport
pub trait GitBackend
pub fn resolve_git_dir(repo_root: &Path) -> Option<PathBuf>
pub fn resolve_common_git_dir(git_dir: &Path) -> PathBuf
pub fn main_checkout_dir_name(repo_root: &Path) -> Option<String>
```

## 🧪 Запуск и тестирование
```bash
rtk cargo test -p ci-core
```
