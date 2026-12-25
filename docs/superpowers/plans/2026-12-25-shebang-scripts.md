# Скрипты без расширения в базе знаний: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

Context packed: crates_ci-core_analysis_detector, crates_ci-core_analysis_scope, crates_ci-core_analysis_scan, crates_ci-core_search, src_cli_hook

**Issue:** [gidragir/context-init#112](https://github.com/gidragir/context-init/issues/112). Начинать после слияния #111 (`detector.rs`) и #113 (`guard.rs`).

**Goal:** скрипт без расширения индексируется так же, как файл того же языка с расширением.

**Architecture:** одна функция в `crates/ci-core/src/analysis/file_kind.rs` отвечает на вопрос «какое расширение у языка этого файла». Имя с расширением решает сразу; у файла без расширения читается первая строка. Все места, которые сейчас берут `Path::extension` ради языка, спрашивают её.

## Решения

1. **Интерпретаторы → расширение:** `python`, `python3`, `python3.N` → `py`; `bash` → `bash`; `sh`, `dash`, `ash` → `sh`; `zsh` → `zsh`; `fish` → `fish`; `node`, `nodejs`, `bun` → `js`; `deno`, `tsx`, `ts-node` → `ts`; `nu` → `nu`; `lua` → `lua`; `pwsh` → `ps1`. Остальные (`perl`, `ruby`, `make`) — не код, как и файлы с их расширениями.
2. **Формы shebang:** `#!/bin/sh`, `#! /bin/sh -e`, `#!/usr/bin/env python3`, `#!/usr/bin/env -S uv run --script` (интерпретатор `uv` неизвестен → пропуск), `#!/usr/bin/env -S python3 -u`, `#!/usr/bin/env VAR=1 bash`, CRLF, UTF-8 BOM перед `#!` (не shebang).
3. **`scope.extensions`:** файл без расширения проходит фильтр по языку из shebang: `extensions = ["py"]` пропускает `bin/tool` с `python3`.
4. **`scan`:** такой файл считается в строке своего языка (`.py`), а не `.none`. Иначе предложенные `scope.extensions` отрежут скрипты проекта, где все они без расширения.
5. **Не входит:** `graph` (только Rust) и `workspace::repo_symbols`. У `.nu` нет ни адаптера, ни оглавления: файл без расширения с `nu` попадает в базу и `pack --files`, но `--toc` пуст и хук молчит, как и для `.nu`.

## Global Constraints

- У файла с расширением первая строка ради языка не читается. Закрепить тестом: файл `a.txt` с `#!/bin/sh` остаётся не кодом.
- Из файла без расширения читается не больше 256 байт; нет чтения — нет языка, ошибки не выводятся. Специальные файлы (FIFO, устройства) не открывать: сначала `metadata().is_file()`.
- За один анализ заголовок файла читается один раз: запоминать в `AnalyzedFileCache`.
- Формат карточек и `L0_index.json` не меняется. Новых зависимостей нет.
- CI запрещает подстроку `1c` (и с кириллической «с») в `crates/`, `src/`, `tests/`.
- TDD; Conventional Commits на английском.

## Review Focus

- **Кэш метрик.** `CACHE_VERSION` содержит отпечаток исходников крейта, старые записи сбрасываются сами; поднимать вручную ничего не нужно.
- **Второго списка языков не появляется:** значения отображения обязаны входить в `SOURCE_CODE_EXTENSIONS`, это проверяет тест.
- **`check` = `update`:** новый скрипт даёт дрейф, `update` убирает его, повторный `update` пуст.

## Task 1: определение языка

**Files:** `crates/ci-core/src/analysis/file_kind.rs`

- [ ] Падающие табличные тесты на все формы из решений 1 и 2, пустой файл, `LICENSE`, бинарный заголовок, не UTF-8.
- [ ] `shebang_ext(first_bytes: &[u8]) -> Option<&'static str>` — чистая функция.
- [ ] `lang_ext_of_content(path, content) -> String` — для мест, где содержимое уже прочитано.
- [ ] `lang_ext(full_path) -> Option<String>` — имя, затем первые 256 байт. Имена функций можно уточнить, число — нет: одна для содержимого, одна для диска.

## Task 2: область, детектор, дайджест, `scan`

**Files:** `crates/ci-core/src/analysis/scope.rs`, `detector.rs`, `subsystems.rs`, `scan.rs`, `cache.rs`

- [ ] Фикстура: `bin/tool` (`python3`, 100 функций), `bin/other.py` с тем же содержимым, `bin/LICENSE`, `bin/blob` (NUL-байты), `src/run` (`bash`).
- [ ] Детектор: `subsystem_extension`, `contains_relevant_files_depth`, плоский `src/`, `module_entries`, `split`, `compute_symbols`, `all_public_symbols`. Символы и дайджест `bin/tool` и `bin/other.py` совпадают.
- [ ] `digest_paths` в `subsystems.rs`: правка публичной функции в `bin/tool` даёт дрейф.
- [ ] `walk` в `scope.rs`: решение 3. `scan_project_with`: решение 4.
- [ ] Файлы, которые область отвергла, не открываются.

## Task 3: `pack`, `search`, `task`, `hook guard`

**Files:** `crates/ci-core/src/analysis/pack.rs`, `crates/ci-core/src/search.rs`, `crates/ci-core/src/analysis/task.rs`, `src/cli/hook/guard.rs`

- [ ] `pack.rs` (`read_raw`), `search.rs` (`declarations_of`), `guard.rs` (`has_outline`): расширение берётся по уже прочитанному содержимому. `search` не читает файл, если язык по имени известен и адаптера нет; файл без расширения читает один раз.
- [ ] `task.rs`: `ext_of` в разделе изменённых методов — по содержимому новой версии, а если файл удалён, старой.
- [ ] `adapter_for_path` удалить, если вызовов не осталось.
- [ ] Тест CLI на фикстуре: `bin/tool` есть в `L0_index.json`, `pack bin --toc`, `pack bin --files bin/tool`, `search <функция>` с адресом `bin/tool:N`; `LICENSE` и `blob` нет. Тест в `tests/guard.rs`: подсказка на `bin/tool` и `src/run`.

## Task 4: проверка на реальных проектах

- [ ] Бинарники `origin/main` и ветки, копии `ai-dotfiles`, `mimir`, `dotfiles`, `omni-dotfiles`, `ygg`, пустые `XDG_*`. Ожидание: добавляются только скрипты с shebang (по подсчёту мастера 5, 5, 3, 1, 1 файл, часть может закрыть область), остальные файлы на месте. Список добавленных — в PR.
- [ ] Крейт `tokio` или другой большой из `~/.cargo/registry/src`: базы совпадают, кроме `generator.build`.
- [ ] Время `init` на каталоге с 10 000 файлов без расширения до и после — в PR.
- [ ] `rtk mise run ship`; базу знаний собрать с пустыми `XDG_CONFIG_HOME` и `XDG_CACHE_HOME`.

## Готово, когда

- критерии приёмки #112 закрыты тестами, PR в `main` с `Fixes #112`;
- в описании PR сказано, что после обновления проекты со скриптами без расширения получат дрейф до первого `update`.
