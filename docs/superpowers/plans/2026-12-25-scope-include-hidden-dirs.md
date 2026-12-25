# `scope.include` открывает скрытые каталоги: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

Context packed: crates_ci-core_analysis_scope, crates_ci-core_analysis_detector, crates_ci-core_analysis_scan

**Issue:** [gidragir/context-init#111](https://github.com/gidragir/context-init/issues/111)

**Goal:** каталог, явно названный в `scope.include`, попадает в базу знаний, поиск и `pack`; `scan` и детектор одинаково решают, что входит в область.

**Architecture:** единственный, кто решает, открыт ли каталог, — обход в `ScopeFilter::walk`. Детектор спрашивает `ScopeFilter::allows_dir` и `files_under` и своих списков не применяет.

## Причина (проверено на 0.10.1)

Описание в issue неточное: дело не в точке в имени.

| Каталог в `include` | `scan` | `init` | Почему теряется |
|---|---|---|---|
| `.agents/**` | виден | нет | `.agents` есть в `IGNORED_DIRS`, детектор проверяет список повторно |
| `vendor/**` | виден | нет | то же, хотя точки в имени нет |
| `.tools/**` | виден | есть | в списке его нет |
| `sub/.hidden/**` | виден | нет | `contains_relevant_files_depth` отбрасывает сегменты с точкой |

Второй дефект: `**/*` в `include` открывает в `walk` все скрытые и служебные каталоги, потому что `explicitly_included` сопоставляет шаблон с именем каталога. Сейчас его скрывает повторная проверка детектора. Если её просто убрать, проекты с `["**/*"]` получат в базу `vendor`, `.github`, `.claude`.

## Утверждённые решения

1. Скрытый (имя с точки) или служебный (`IGNORED_DIRS`) каталог открывает только шаблон, в котором он назван буквально: `.agents/**`, `sub/.hidden/*.py`. Шаблоны `**/*`, `**/*.py`, `.*/**` его не открывают.
2. Внутри открытого каталога правило то же: `.agents/**` не открывает `.agents/x/node_modules` и `.agents/.cache`.
3. Последствие принято: проект с `**/*` потеряет из базы каталоги вроде `.tools/`, пока не назовёт их явно.

## Global Constraints

- Новых зависимостей нет. Формат карточек, индекса и вывод `check --compact` не меняются.
- `.git` и `ALWAYS_IGNORED_RUNTIME_DIRS` остаются закрытыми при любом `include`.
- Правило для вложенных клонов Git (`entry.path().join(".git").exists()`) не меняется: для него остаётся прежнее условие `explicitly_allowed`.
- Правило для файлов (`is_ignored_filename` вместе с `explicitly_included`) не меняется.
- CI запрещает подстроку `1c` (и с кириллической «с») в `crates/`, `src/`, `tests/`.
- TDD: сначала падающий тест. Commit messages — Conventional Commits на английском.

## Review Focus

- `ScopeFilter::is_dir`, `is_file`, `read_dir`, `exists` смотрят в файловую систему и не знают об области. Проверку по `IGNORED_DIRS` в детекторе нужно **заменить** на `ctx.scope.allows_dir(&path)`, а не удалить.
- Без `include` база любого проекта не меняется ни на байт.

## Task 1: правило открытия каталога в `scope.rs`

**Files:** `crates/ci-core/src/analysis/scope.rs`

- [ ] Падающие тесты в `mod tests` (проверять `ScopeFilter::files()`), фикстура: `src/a.py`, `.agents/t/a.py`, `.agents/t/node_modules/m.js`, `.agents/.cache/c.py`, `vendor/lib/v.py`, `sub/.hidden/h.py`, `.tools/x.py`:

  | `include` | В области |
  |---|---|
  | `[]` | только `src/a.py` |
  | `["**/*"]` | только `src/a.py` |
  | `["**/*", ".agents/**"]` | `src/a.py`, `.agents/t/a.py` |
  | `["**/*", "vendor/**"]` | `src/a.py`, `vendor/lib/v.py` |
  | `["**/*", "sub/.hidden/**"]` | `src/a.py`, `sub/.hidden/h.py` |
  | `["**/*", "./.agents/t/*.py"]` | `src/a.py`, `.agents/t/a.py` |

- [ ] Новая функция, например `include_names_dir(rel_dir: &str, patterns: &[String]) -> bool`: истина, если начальные сегменты без `*?[{` хотя бы одного шаблона равны `rel_dir` или продолжают его (`rel_dir` + `/`). Обход идёт сверху вниз, поэтому родителей проверять не нужно. Ветки «после подстановочного знака разрешено всё», как в `include_allows_dir_traversal`, в ней быть не должно.
- [ ] Применить её к скрытым и служебным каталогам в двух местах `walk`: в `filter_entry` и в `hidden_only` (диагностический обход `scan --include-hidden`). `explicitly_allowed` оставить только для вложенных клонов Git.
- [ ] Существующие тесты `scope.rs` и `scan.rs` проходят без изменения ожиданий. Если какой-то тест закреплял открытие каталога через `**/*`, поправить его и написать об этом в PR.

## Task 2: детектор доверяет области

**Files:** `crates/ci-core/src/analysis/detector.rs`, `crates/ci-core/src/analysis/detector/tests.rs`

- [ ] Падающие тесты: `analyze_project_with` на той же фикстуре с `["**/*", ".agents/**", "vendor/**", "sub/.hidden/**"]` даёт подсистемы с файлами `.agents/t/a.py`, `vendor/lib/v.py`, `sub/.hidden/h.py` и без `node_modules`; с `["**/*"]` и без `include` этих файлов нет.
- [ ] Заменить проверки каталогов по `IGNORED_DIRS`, `is_ignored_path` и `starts_with('.')` на `ctx.scope.allows_dir`: `discover_subsystems` (workspace members, `MONOREPO_PARENT_DIRS`, подкаталоги `src/`, верхний уровень, основной цикл), `module_entries`, `analyze_module_in_place`.
- [ ] В `contains_relevant_files_depth` и `collect_files_recursive_excluding` проверки сегментов убрать: `files_under` уже отдаёт только файлы области. Проверку `starts_with('.')` у файлов в `MONOREPO_PARENT_DIRS` не трогать.
- [ ] `is_ignored_path` удалить, если вызовов не осталось (упоминание в `AGENTS.md` заменить на правило из решений 1 и 2). `IGNORED_DIRS` остаётся: его использует `scope.rs`.
- [ ] `test_ignored_dirs_in_subsystem_discovery` проходит без изменения ожиданий, в том числе workspace members, указывающие в служебные каталоги.

## Task 3: сквозной сценарий и справка

**Files:** `tests/cli.rs`, описание `include` в `ScopeConfig` и шаблоне `config init` (`crates/ci-core/src/config.rs`)

- [ ] Тест CLI: `init` без `include`; затем в `.context-init.toml` добавлен `include = ["**/*", ".agents/**"]`; `check --exit-code` сообщает о дрейфе и называет новую подсистему; `update` добавляет её; повторный `check` чистый, повторный `update` ничего не меняет.
- [ ] В том же тесте `search <функция из .agents>` и `pack <id> --toc` находят файл.
- [ ] Одна фраза в описании `include`: скрытые и служебные каталоги нужно называть буквально, `**/*` их не открывает.

## Task 4: проверка на реальных проектах

- [ ] Собрать бинарники из `origin/main` и из ветки. На копиях (не в самих каталогах) `ai-dotfiles`, `context-init`, `mimir` и одного большого крейта из `~/.cargo/registry/src` выполнить `init` обоими, с пустыми `XDG_CONFIG_HOME`, `XDG_CACHE_HOME`, `XDG_DATA_HOME`; `diff -r` каталогов `.context-init/knowledge` пуст. Любое отличие объяснить в PR.
- [ ] `rtk mise run ship`, просмотреть дифф базы знаний, закоммитить вместе с кодом.

## Готово, когда

- все критерии приёмки #111 закрыты тестами;
- PR в `main` содержит `Fixes #111`, таблицу «до и после» по четырём каталогам из раздела «Причина» и результат Task 4.
