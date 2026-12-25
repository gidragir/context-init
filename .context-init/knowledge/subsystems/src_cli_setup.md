---
directory: src/cli/setup
source:
  kind: git
  blob_sha: 694484cca2b96302de46e6ca4c717b3bbcf01a43629b39c32b2eda3a6f6c9631
  commit_sha: 26c647dec014fc4b9858920bccd8b965162d092c
generated_by:
  component: context-init
  role: update
  model: none
freshness:
  total_entries: 5
  sampled_entries: 5
  unsampled_entries: 0
  pending_child_changes: 0
---

# Подсистема: Cli Setup (L1)

Подсистема `src/cli/setup` с ключевыми точками входа: src/cli/setup/mod.rs

> **Идентификатор:** `src_cli_setup`
> **Теги:** Rust (Cargo), src_cli_setup

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `src/cli/setup/harness.rs` | Исходный код |
| `src/cli/setup/merge.rs` | Исходный код |
| `src/cli/setup/mod.rs` | ⭐ Точка входа |
| `src/cli/setup/remove.rs` | Исходный код |
| `src/cli/setup/rules.rs` | Исходный код |

## 🔑 Ключевой контракт и экспорты
```text
pub struct SetupArgs
pub enum SetupTarget
pub struct SetupPlan
pub fn plan_setup(h: Harness, dirs: &HomeDirs, exe: &Path) -> Result<SetupPlan>
pub fn plan_setup_with_rtk(h: Harness, dirs: &HomeDirs, exe: &Path, rtk: bool, ) -> Result<SetupPlan>
pub fn run(args: &SetupArgs) -> Result<ExitCode>
pub struct HomeDirs
pub enum Harness
pub enum ConfigFormat
pub enum RuleTarget
```

## 🧪 Запуск и тестирование
```bash
rtk mise run test
```
