# Декомпозиция бэклога context-init: атомарные задачи и проверка гипотезы о повторах

> **Дата:** 2026-11-29 · **Промт:** `docs/superpowers/prompts/2026-11-29-backlog-decomposition-prompt.md` · **Статус:** документ, без публикации задач
> **Context packed:** — (`context_pack` не вызывался; сверка шага 2.2 выполнена точечно через `rtk rg` и `--help` бинаря по подсистемам `crates_ci-core_git`, `crates_ci-core_storage`, `crates_ci-core_analysis_detector`, `crates_ci-core_analysis_generator`, `crates_ci-core_analysis_lang`, `crates_ci-llm_enrich`, `crates_ci-mcp_handlers`, `crates_ci-mcp_pipeline`, `src_cli`)

Источники:

| Группа | Источник | Атомов |
|---|---|---|
| `PLAN` | `docs/superpowers/plans/2026-11-29-update-idempotency.md` (= context-init#4) | 22 |
| `SPEC` | `docs/superpowers/specs/2026-11-29-symbol-graph-design.md` | 21 |
| `INBOX` | `inbox/*.md` — 7 отчётов ai-dotfiles по 0.5.1 (не закоммичены) | 38 |
| `BOARD` | Projects v2 #5: context-init#3, #4, #5; ai-dotfiles#10 (как ref); прочие пропущены как не относящиеся к context-init | 5 |

## Вердикт гипотезы

`metrics: open_atoms=85; overlap_atoms=29; overlap_rate=0.341; all_atoms=86; overlap_rate_with_fixed=0.337; cores=3; cores_3groups=2`

| Метрика | Значение |
|---|---|
| `overlap_rate` (open) | **0.341** = 29 / 85 |
| `overlap_rate` с учётом fixed | 0.337 = 29 / 86 |
| Ядер всего / пересекающих ≥ 3 групп | 3 / 2 |
| Справочно: то же без атомов `PLAN` | 0.143 = 9 / 63 |
| Справочно: кластеров с ≥ 2 группами | 3 / 39 |
| Справочно: кластеров с ≥ 2 документами (документный уровень) | 11 / 39 |

**Итог: гипотеза подтверждена** (порог мастер-сессии: `overlap_rate ≥ 0.25` и ≥ 1 ядро на ≥ 3 группах — оба выполнены).

- Повторы сконцентрированы, а не размазаны: межгрупповых кластеров всего 3 из 39, но в них 29 атомов.
- Главное ядро — C-01 (свежесть карточки по содержимому рабочего дерева): план #4, отчёты INBOX и issue #4 описывают одну причину; T-02 + T-03 + T-04 закрывают все атомы C-01 (23), а T-02/T-03 разблокируют T-04, T-05, T-23, T-31.
- Метрика чувствительна к гранулярности плана: без атомов `PLAN` доля падает до 0.143 — независимые наблюдатели (INBOX/BOARD/SPEC) пересекаются реже, чем кажется.
- Второе ядро — C-14 (hook + плагин): SPEC P1, отчёт миграции плагина и context-init#3 требуют, чтобы интеграцию поставлял бинарь; T-16 разблокирует T-17.
- Остальной INBOX — в основном уникальные UX-находки по 0.5.1; часть ложных наблюдений объясняется бинарём 0.3.0 в PATH (C-08 → C-33 fixed, C-07).

## Матрица повторов

| кластер | имя | PLAN | SPEC | INBOX | BOARD | групп | статус | related |
|---|---|---|---|---|---|---|---|---|
| C-01 | Свежесть карточки по содержимому дерева | P-02, P-03, P-04, P-05, P-06, P-07, P-08, P-09, P-10, P-11, P-12, P-13, P-14, P-15, P-16, P-19, P-20, P-21, P-22 |  | IA-08, IA-09, IB-04 | B-04 | 3 | open: `git.rs`: нет `--untracked-files=all`, `blob_sha_for` — tree SHA HEAD; кодовых коммитов после 15.11 нет | C-03, C-04, C-20, C-28 |
| C-02 | Порядок mise/custom-команд недетерминирован | P-01 |  | IA-15 |  | 2 | open: `storage.rs:396`, `detector/mise.rs:12` — `HashMap` | C-15, C-35 |
| C-03 | Legacy 40-hex blob_sha в ручных карточках | P-17, P-18 |  |  |  | 1 | open: план не исполнен | C-01 |
| C-04 | LLM переописывает неизменные подсистемы |  |  | IA-16, IB-09 |  | 1 | open: `ci-llm/src/enrich.rs`: нет гейта по неизменному хэшу | C-01 |
| C-05 | Имя проекта в git worktree |  |  |  | B-05 | 1 | open: issue открыт; `resolve_common_git_dir` уже есть (`git.rs:363`) | C-06, C-17 |
| C-06 | Prune удаляет карточки в worktree |  |  | IA-07 |  | 1 | open: `generator.rs:730`: prune любого отсутствующего пути | C-05 |
| C-07 | Шум check при бинаре старше генератора |  |  | IA-11 |  | 1 | partial: guard `generator.rs:596` есть; подавление прочих категорий и совет update не проверены | C-08 |
| C-08 | Дубли бинаря context-init в PATH |  |  | IA-10, IB-21 |  | 1 | partial: `which -a`: 0.3.0 из `~/.cargo/bin` нет, остались `.local/bin` + mise install + shim | C-07, C-33 |
| C-09 | Неполный отчёт check |  |  | IA-12, IB-17 |  | 1 | open: `src/cli/check.rs:36`: `git_stale` — bool без id | - |
| C-10 | Дробление плоских каталогов на подсистемы |  |  | IB-03 |  | 1 | open: в детекторе только порог 1000 токенов на файл | C-37 |
| C-11 | Бюджет вывода pack |  |  | IB-05, IB-08 |  | 1 | partial: `--max-lines`/`--cursor` есть (95f9d42); деградация целиком в toc, у `--files` нет лимита по умолчанию | - |
| C-12 | TOC для Nushell и Bash |  |  | IB-06 |  | 1 | open: в `analysis/lang` нет nu/sh | C-16 |
| C-13 | Поиск определения без MCP |  |  | IA-02, IA-05 |  | 1 | open: в `context-init --help` нет команды | C-15 |
| C-14 | Нативная интеграция: hook и плагин |  | S-20 | IB-01, IB-02 | B-01 | 3 | open: в `context-init --help` нет `hook`/`plugin` | C-21 |
| C-15 | Ядро SymbolGraph и CLI graph |  | S-01, S-03, S-06, S-09, S-12, S-14 |  |  | 1 | open: spec, кода нет | C-02, C-13 |
| C-16 | Извлечение ссылок в адаптерах языков |  | S-02, S-18 |  |  | 1 | open: spec, кода нет | C-12, C-22 |
| C-17 | Общий кэш графа для worktree |  | S-04, S-08, S-15, S-17 |  |  | 1 | open: spec, кода нет | C-05 |
| C-18 | MCP-инструмент context_graph |  | S-05, S-10, S-13, S-16, S-19 |  |  | 1 | open: spec, кода нет | C-21 |
| C-19 | Рёбра подсистем в L1-карточках |  | S-07, S-11 |  |  | 1 | open: spec, кода нет | - |
| C-20 | commit_sha вне версионируемых карточек |  | S-21 |  |  | 1 | open: spec P2; противоречит инварианту P-21 | C-01 |
| C-21 | Роли ci-mcp и LSP в шаблоне |  |  |  | B-02 | 1 | open: issue открыт | C-14, C-18 |
| C-22 | Ссылки метаданных 1С (mdo/bsl) |  |  |  | B-03 | 1 | unverified: идея «рассмотреть» без критериев | C-16 |
| C-23 | Индекс симлинков хоста |  |  | IA-03 |  | 1 | open: нет модуля | - |
| C-24 | Кросс-репо поиск скиллов и AGENTS.md |  |  | IA-04 |  | 1 | open: нет поиска по `.agents/skills` | C-27 |
| C-25 | Метрика токенов, сэкономленных pack |  |  | IA-06 |  | 1 | open: EfficiencySignal в проде не создаётся (memory repo) | - |
| C-26 | Прогноз размера AGENTS.md |  |  | IA-13 |  | 1 | open: у `update` нет `--dry-run` | C-36 |
| C-27 | Ранжирование tests-подсистем в поиске |  |  | IB-19 |  | 1 | unverified: не проверялось (бюджет) | C-24 |
| C-28 | Сборка KB по индексу, не по дереву |  |  | IA-14 |  | 1 | open: update читает рабочее дерево; ADR 0001 закрепляет дерево | C-01 |
| C-29 | LLM в init --dry-run |  |  | IB-10 |  | 1 | unverified: `dry_run` не найден в `src/cli/mod.rs` | - |
| C-30 | Отчёт о подсистемах без описания |  |  | IB-11 |  | 1 | unverified: не проверялось (бюджет) | C-04 |
| C-31 | Происхождение значений config show |  |  | IB-12 |  | 1 | unverified: не проверялось (бюджет) | - |
| C-32 | Справка по алиасам моделей и --deep |  |  | IB-13 |  | 1 | unverified: не проверялось (бюджет) | - |
| C-33 | Флаги --toc/--prune против доков |  |  | IB-14 |  | 1 | fixed: флаги есть в 0.5.1 (`pack --help`, `update --help`; toc — c1b999f); отказ давал бинарь 0.3.0 из PATH | C-08 |
| C-34 | Псевдо-ADR 0001 в knowledge |  |  | IB-15 |  | 1 | open: `generator.rs:487` пишет `adr/0001_initial_architecture.md` | - |
| C-35 | Пустой cli/commands.md |  |  | IB-16 |  | 1 | unverified: `integrations.mise` по умолчанию true — гипотеза отчёта не подтверждена | C-02 |
| C-36 | touch_agents_md игнорируется CLI |  |  | IB-18 |  | 1 | open: флаг читается только в `ci-mcp/src/handlers.rs:767,1011` | C-26 |
| C-37 | Наследование [scope] exclude |  |  | IB-20 |  | 1 | unverified: не проверялось (бюджет) | C-10 |
| C-38 | Субагенты без context-init pack |  |  | IA-01 |  | 1 | open: ai-dotfiles, вне кода context-init | - |
| C-39 | Порог прямого чтения 50 строк |  |  | IB-07 |  | 1 | open: ai-dotfiles, правило | - |
| C-40 | Nushell merge deep обрезает hooks |  |  | IB-22 |  | 1 | open: ai-dotfiles | - |

Связи `related` — общий симптом или ключевое слово без общей причины (инвариант 4): например, C-05/C-06/C-17 (worktree), C-02/C-15 (`BTreeMap`), C-01/C-28 (источник хэша: дерево против индекса).

## Общие ядра

| ядро | что общее | группы | задачи | снимает |
|---|---|---|---|---|
| K-1 = C-01 | причина: свежесть по истории коммитов и tree SHA HEAD вместо содержимого рабочего дерева (`crates_ci-core_git`) | PLAN, INBOX, BOARD | T-02, T-03, T-04 | 23 атомов; T-02/T-03 блокируют T-04, T-05, T-23, T-31 |
| K-2 = C-14 | место: интеграция с агентом поставляется бинарём (`src_cli_setup` + `context-init hook`) | SPEC, INBOX, BOARD | T-16, T-17 | IB-01, IB-02, B-01, S-20; часть context-init#3 |
| K-3 = C-02 | место: `HashMap` в `custom`-командах (`storage.rs`, `detector/mise.rs`) | PLAN, INBOX | T-01 | IA-15, P-01; предпосылка пустого diff в T-04 (#4) |

Ядра по правилу «задача блокирует задачи из ≥ 2 групп»: T-01, T-02, T-03, T-16. T-18 (ядро SymbolGraph) блокирует 4 задачи, но все из `SPEC` — не ядро.

## Реестр задач

| id | заголовок | repo | польза | критерии приёмки | размер | подсистемы | covers | blocked_by | blocks | related | board | plan |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| T-01 | `fix(storage): order custom commands deterministically` | context-init | повторный update не даёт диффа в `L0_index.json` и `cli/commands.md` | 1) unit-тест: custom сериализуется по ключам; 2) два update подряд → `rtk git diff --exit-code .context-init/` | S | crates_ci-core_storage, crates_ci-core_analysis_detector | C-02: P-01, IA-15 | - | T-04 | T-37 | ⊂ context-init#4 | plan:Task 1 |
| T-02 | `fix(git): hash directories from working-tree content` | context-init | `blob_sha` отражает реальное содержимое; update и check согласны до и после коммита | 1) тесты dirty/untracked/rename/submodule/symlink/autocrlf: хэш до коммита = после; 2) паритет `SystemGitBackend::blob_sha` и `blob_sha_for` | L ⚠ нарушает критерий 5 (L, 14 атомов краевых случаев) | crates_ci-core_git | C-01: P-02, P-03, P-04, P-05, P-06, P-07, P-08, P-09, P-10, P-11, P-12, P-13, P-14, P-21 | - | T-03, T-31 | T-31 | ⊂ context-init#4 | plan:Task 2 |
| T-03 | `fix(git): mark card fresh when recorded content hash matches` | context-init | нет ложного `git_stale` после коммита/rebase и после update до коммита | 1) update → commit → `check --exit-code` = 0; 2) пустой/невалидный `commit_sha` → stale без вызова git | M | crates_ci-core_git | C-01: P-15, P-16, IA-08, IA-09, IB-04 | T-02 | T-04, T-05, T-23 | - | ⊂ context-init#4 | plan:Task 3 |
| T-04 | `fix(update): migrate legacy blob_sha and test idempotent cycle` | context-init | ручные карточки не остаются stale навсегда; цикл edit→update→commit→update даёт пустой diff | 1) CLI-тест цикла с новым каталогом: `check` exit 0; 2) тест миграции 40-hex → 64-hex только для чистого каталога | M ⚠ нарушает критерий 4: две независимые пользы (миграция C-03 и e2e C-01) | crates_ci-core_analysis_generator, tests | C-03: P-17, P-18; C-01: P-19, P-20, P-22, B-04 | T-01, T-03 | - | - | ⊂ context-init#4 | plan:Task 4 |
| T-05 | `fix(enrich): skip llm re-description of unchanged subsystems` | context-init | update не переписывает описания и строки AGENTS.md неизменных подсистем | 1) два update подряд с mock-провайдером → 0 вызовов LLM на втором; 2) diff AGENTS.md пуст | M | crates_ci-llm_enrich, crates_ci-core_analysis_generator | C-04: IA-16, IB-09 | T-03 | - | T-33 | new | - |
| T-06 | `fix(detector): name project after main repository in worktree` | context-init | AGENTS.md и `cli/commands.md` в worktree не получают имя каталога worktree (переиспользует `resolve_common_git_dir` (`git.rs:363`)) | тест на временном worktree: имя = basename родителя `git rev-parse --git-common-dir` | S | crates_ci-core_analysis_detector, crates_ci-core_git | C-05: B-05 | - | - | T-07, T-20 | = context-init#5 | - |
| T-07 | `fix(update): keep worktree-absent subsystems on prune` | context-init | `update --prune` в worktree не удаляет карточки подсистем, которых нет только в этом дереве | 1) тест: worktree без untracked-каталога основного checkout → карточка сохранена; 2) вывод перечисляет удаляемые id с причиной | S | crates_ci-core_analysis_generator | C-06: IA-07 | - | - | T-06 | new | - |
| T-08 | `fix(check): report only upgrade error when generator is newer` | context-init | старый бинарь не советует update и не печатает ложные untracked/stale | тест с generator 99.0.0: одна строка ошибки, нет untracked/stale и совета update | S | src_cli, crates_ci-core_analysis_generator | C-07: IA-11 | - | - | T-09 | new | - |
| T-10 | `feat(check): list stale ids and every counter category` | context-init | одна строка `check --compact` показывает, какие подсистемы устарели и куда отнесены все | 1) compact-вывод содержит `git_stale=[id,...]`; 2) тест: сумма счётчиков = числу подсистем | S | src_cli, crates_ci-mcp_pipeline | C-09: IA-12, IB-17 | - | - | - | new | - |
| T-11 | `feat(detector): add minimum size for split subsystems` | context-init | плоские каталоги не дробятся на десятки однофайловых подсистем | тест: каталог из мелких файлов ниже `min_subsystem_tokens` → одна подсистема | M | crates_ci-core_analysis_detector, crates_ci-core_config | C-10: IB-03 | - | - | T-39 | new | - |
| T-12 | `feat(pack): fill line budget with compressed central files` | context-init | `pack --compress --max-lines` отдаёт код за один вызов вместо голого toc | тест: подсистема сверх бюджета → сжатый код ≥ 1 файла + toc остальных, ≤ max-lines | M | src_cli_pack | C-11: IB-05 | - | - | T-13 | new | - |
| T-13 | `feat(pack): cap files output with cursor by default` | context-init | батч `pack --files` не усекается рантаймом IDE посередине | без `--max-lines` вывод ≤ лимита по умолчанию и заканчивается подсказкой `--cursor` | S | src_cli_pack | C-11: IB-08 | - | - | T-12 | new | - |
| T-14 | `feat(lang): extract nushell and bash functions into toc` | context-init | TOC скриптовых репозиториев показывает функции | `pack --toc` на `.nu`/`.sh` перечисляет `def`/`export def`/функции со строками | S | crates_ci-core_analysis_lang, crates_ci-core_analysis_lang_text | C-12: IB-06 | - | - | - | new | - |
| T-15 | `feat(cli): add symbol definition lookup command` | context-init | субагент без MCP находит определение символа одним вызовом | `context-init where <Symbol>` печатает `file:line` из TOC-символов; тест на фикстуре | M | src_cli, crates_ci-core_analysis_pack | C-13: IA-02, IA-05 | - | - | T-18 | new | - |
| T-16 | `feat(cli): add pre-tool-use hook subcommand` | context-init | хук резолвит подсистему файла в бинаре, без fork bash+jq на каждый Read | `context-init hook pre-tool-use < event.json` → JSON-решение с `subsystem_id`; тест блокировки knowledge-путей | M | src_cli, new:hook | C-14: IB-01 | - | T-17 | - | new | - |
| T-17 | `feat(setup): generate claude code plugin with mcp and hooks` | context-init | интеграция ставится одной командой setup вместо ручного патча конфигов (`context_explore` из S-20 остаётся P1 по спеке) | `setup --plugin` создаёт `plugin.json`, `.mcp.json`, hooks с вызовом `context-init hook`; snapshot-тест | M | src_cli_setup, new:claude-plugin | C-14: IB-02, B-01, S-20 | T-16 | - | T-24 | ⊂ context-init#3 | - |
| T-18 | `feat(graph): build rust symbol graph with graph cli` | context-init | агент получает callers/callees Rust-символа одной командой вместо каскада rg (включает `extract_references` для Rust как минимального потребителя) | 1) `context-init graph --mode callers --file <f>` на context-init даёт ожидаемых вызывающих; 2) юнит-тесты tier/ambiguous/цикла | M | crates_ci-core_analysis, src_cli | C-15: S-01, S-03, S-06, S-09, S-12, S-14 | - | T-19, T-20, T-21, T-22 | T-15 | new | - |
| T-19 | `feat(lang): extract references in brace and bsl adapters` | context-init | граф работает для TS/JS и BSL | тест `graph --mode callers` на фикстурах brace/BSL (BSL регистронезависимо); Kotlin/Python — default без паники | M | crates_ci-core_analysis_lang, crates_ci-core_analysis_lang_kotlin | C-16: S-02, S-18 | T-18 | - | T-25 | new | - |
| T-20 | `perf(cache): share symbol graph cache across worktrees` | context-init | новый worktree получает граф тёплым (< 30 мс) без переиндексации | 1) тест двух worktree: общий `graph_v1.json`, cache hit, `git status` чист; 2) замер холодной сборки < 150 мс | M | crates_ci-core_analysis_cache, crates_ci-core_storage | C-17: S-04, S-08, S-15, S-17 | T-18 | - | T-06 | new | - |
| T-21 | `feat(mcp): add context_graph tool` | context-init | MCP-агенты получают callers/callees/impact с пагинацией одним инструментом | интеграционные тесты трёх режимов, cursor, отказ на `..`/NUL; AGENTS.md описывает `context_graph` | M | crates_ci-mcp_tools, crates_ci-mcp_handlers | C-18: S-05, S-10, S-13, S-16, S-19 | T-18 | - | T-24 | new | - |
| T-22 | `feat(analysis): add subsystem dependency edges to l1 cards` | context-init | L1-карточка показывает, от каких подсистем зависит модуль | тест: карточка содержит зависимости с `min_confidence`; `L0_index.json` и `CURRENT_L0_SCHEMA_VERSION=4` без изменений | S | crates_ci-core_analysis, crates_ci-core_analysis_generator | C-19: S-07, S-11 | T-18 | - | T-03 | new | - |
| T-23 | `refactor(okf): move commit_sha out of versioned l1 cards` | context-init | коммит базы знаний больше не порождает churn `commit_sha` (противоречит инварианту плана P-21 — отдельное решение (P2)) | update → commit → update: в карточках нет `commit_sha`, check по `blob_sha`; ADR о снятии инварианта плана | M | crates_ci-core_analysis_generator, crates_ci-core_git | C-20: S-21 | T-03 | - | - | new | - |
| T-24 | `docs(setup): separate ci-mcp and lsp roles in agents template` | context-init | агент выбирает ci-mcp для контекста подсистем и LSP для символов без проб | шаблон AGENTS.md содержит раздел ролей; snapshot-тест setup | S | src_cli_setup | C-21: B-02 | - | - | T-17, T-21 | ⊂ context-init#3 | - |
| T-25 | `docs(adr): decide on 1c metadata link validation` | context-init | решение (микро-LSP или проверка в check) зафиксировано до кода | ADR в `docs/adr` с выбранным вариантом и оценкой | S | crates_ci-core_analysis_lang_mdo | C-22: B-03 | - | - | T-19 | ⊂ context-init#3 | - |
| T-26 | `feat(workspace): index host link targets to subsystems` | context-init | агент отвечает, какой файл репозитория стоит за путём хоста | `links.toml` разбирается; поиск по пути цели возвращает подсистему источника | M | crates_ci-core_config, new:links-index | C-23: IA-03 | - | - | - | new | - |
| T-27 | `feat(search): search skills and agents files across workspace` | context-init | скиллы соседних репозиториев находятся через context-init | `context_search` в workspace возвращает `.agents/skills/*/SKILL.md` соседнего репо | M | crates_ci-mcp_handlers, new:cross-repo-search | C-24: IA-04 | - | - | T-30 | new | - |
| T-28 | `feat(telemetry): report tokens saved by pack per session` | context-init | эффект pack измерим числом | после pack в telemetry-логе есть EfficiencySignal с `saved_tokens > 0` | M | crates_ci-core_telemetry, src_cli_pack | C-25: IA-06 | - | - | - | new | - |
| T-29 | `feat(update): add dry-run with agents md size forecast` | context-init | бюджет AGENTS.md проверяется до записи | `update --dry-run` печатает прогноз байт AGENTS.md; `git status` чист | S | src_cli, crates_ci-core_analysis_generator | C-26: IA-13 | - | - | T-38 | new | - |
| T-30 | `feat(search): rank test subsystems below source code` | context-init | поиск сначала отдаёт код, а не тесты | тест: совпадение в имени tests-подсистемы → исходная подсистема выше | S | crates_ci-mcp_handlers | C-27: IB-19 | - | - | T-27 | new | - |
| T-31 | `feat(update): build knowledge base from index snapshot` | context-init | коммит пересборки KB не захватывает чужие незакоммиченные правки (только opt-in: по умолчанию ADR 0001 — рабочее дерево) | `update --from-index` при грязном дереве строит карточки по индексу; тест | M | crates_ci-core_git, crates_ci-core_analysis_generator | C-28: IA-14 | T-02 | - | - | new | - |
| T-32 | `fix(init): skip llm calls in dry-run` | context-init | dry-run не грузит модель в GPU | `init --dry-run` с mock-провайдером → 0 вызовов | S | src_cli, crates_ci-llm_router | C-29: IB-10 | - | - | - | new | - |
| T-33 | `feat(enrich): list subsystems left without description` | context-init | видно, какие подсистемы не получили описание и почему | итог init/update перечисляет id и причину (timeout/empty/error); тест с ошибкой провайдера | S | crates_ci-llm_enrich | C-30: IB-11 | - | - | T-05 | new | - |
| T-34 | `feat(config): show value origin and warn on disabled llm` | context-init | понятно, откуда значение и почему LLM молчит | `config show` печатает источник каждого ключа; при ролях none — предупреждение | S | crates_ci-core_config, src_cli | C-31: IB-12 | - | - | - | new | - |
| T-35 | `docs(cli): document model aliases and deep flag in help` | context-init | настройка ollama без чтения исходников | `--help` и `config init` описывают `[models.alias]` и что `--deep` не про LLM | S | src_cli | C-32: IB-13 | - | - | - | new | - |
| T-36 | `fix(generator): stop emitting placeholder adr` | context-init | `knowledge/adr` не шумит в диффе дублем L0 | тест: init/update не создаёт `adr/0001_initial_architecture.md` | S | crates_ci-core_analysis_generator | C-34: IB-15 | - | - | - | new | - |
| T-37 | `fix(detector): skip empty commands file without mise tasks` | context-init | `cli/commands.md` либо содержит задачи mise, либо не создаётся | фикстура с `mise.toml` → задачи в commands.md; без задач файл не пишется | S | crates_ci-core_analysis_detector, crates_ci-core_storage | C-35: IB-16 | - | - | T-01 | new | - |
| T-38 | `fix(cli): honor touch_agents_md in update` | context-init | update не трогает корневой AGENTS.md при `touch_agents_md=false` | тест: конфиг false → AGENTS.md байт-в-байт без изменений после update | S | src_cli, crates_ci-core_analysis_generator | C-36: IB-18 | - | - | T-29 | new | - |
| T-39 | `feat(config): inherit scope exclude from global config` | context-init | исключения `tests/**` задаются один раз глобально | тест: глобальный `[scope] exclude` применяется к проекту; локальный дополняет | S | crates_ci-core_config | C-37: IB-20 | - | - | T-11 | new | - |

### Вне context-init

| id | заголовок | repo | польза | критерии приёмки | размер | подсистемы | covers | blocked_by | blocks | related | board | plan |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| T-09 | `chore(host): keep a single context-init binary on path` | host | `mise run` и хуки вызывают один бинарь актуальной версии | `which -a context-init` — один реальный бинарь (shim mise указывает на него) | S | - | C-08: IA-10, IB-21 | - | - | T-08 | new | - |
| T-40 | `docs(agents): pass context-init pack commands to subagents` | ai-dotfiles | субагенты отвечают на фактовые вопросы через pack, а не каскадом rg | промпт dispatch code-scout содержит `rtk context-init pack <id> --toc` | S | - | C-38: IA-01 | - | - | - | new | - |
| T-41 | `docs(rules): raise direct-read threshold for context-init rule` | ai-dotfiles | файлы 80–150 строк читаются напрямую без лишнего pack | правило указывает порог 150–200 строк | S | - | C-39: IB-07 | - | - | - | new | - |
| T-42 | `fix(setup): overwrite hook arrays in nushell deep merge` | ai-dotfiles | `hooks.PreToolUse` не обрезается при merge | `scripts/setup/agents.nu` с `merge deep --strategy=overwrite`; массив хуков сохраняет все элементы | S | - | C-40: IB-22 | - | - | - | new | - |

Межрепо-связь только одна: T-09 (host) `related` T-08 — дубль бинаря порождает шум, который T-08 гасит со стороны context-init; в граф context-init T-09 не входит.

## Граф

```mermaid
graph TD
  T01["T-01 fix(storage)"]
  T02["T-02 fix(git)"]
  T03["T-03 fix(git)"]
  T04["T-04 fix(update)"]
  T05["T-05 fix(enrich)"]
  T06["T-06 fix(detector)"]
  T07["T-07 fix(update)"]
  T08["T-08 fix(check)"]
  T10["T-10 feat(check)"]
  T11["T-11 feat(detector)"]
  T12["T-12 feat(pack)"]
  T13["T-13 feat(pack)"]
  T14["T-14 feat(lang)"]
  T15["T-15 feat(cli)"]
  T16["T-16 feat(cli)"]
  T17["T-17 feat(setup)"]
  T18["T-18 feat(graph)"]
  T19["T-19 feat(lang)"]
  T20["T-20 perf(cache)"]
  T21["T-21 feat(mcp)"]
  T22["T-22 feat(analysis)"]
  T23["T-23 refactor(okf)"]
  T24["T-24 docs(setup)"]
  T25["T-25 docs(adr)"]
  T26["T-26 feat(workspace)"]
  T27["T-27 feat(search)"]
  T28["T-28 feat(telemetry)"]
  T29["T-29 feat(update)"]
  T30["T-30 feat(search)"]
  T31["T-31 feat(update)"]
  T32["T-32 fix(init)"]
  T33["T-33 feat(enrich)"]
  T34["T-34 feat(config)"]
  T35["T-35 docs(cli)"]
  T36["T-36 fix(generator)"]
  T37["T-37 fix(detector)"]
  T38["T-38 fix(cli)"]
  T39["T-39 feat(config)"]
  T01 --> T04
  T02 --> T03
  T02 --> T31
  T03 --> T04
  T03 --> T05
  T03 --> T23
  T16 --> T17
  T18 --> T19
  T18 --> T20
  T18 --> T21
  T18 --> T22
  T01 -.- T37
  T05 -.- T33
  T06 -.- T07
  T06 -.- T20
  T11 -.- T39
  T12 -.- T13
  T15 -.- T18
  T17 -.- T24
  T19 -.- T25
  T21 -.- T24
  T03 -.- T22
  T27 -.- T30
  T29 -.- T38
  classDef core fill:#f9d77e,stroke:#b8860b,stroke-width:2px
  class T01,T02,T03,T04,T16,T17 core
```

## Волны

| волна | задачи (по убыванию пользы) |
|---|---|
| 1 | T-02, T-01, T-38, T-06, T-07, T-16, T-18, T-10, T-12, T-13, T-36, T-37, T-11, T-08, T-14, T-15, T-24, T-25, T-26, T-27, T-28, T-29, T-30, T-32, T-33, T-34, T-35, T-39 |
| 2 | T-03, T-17, T-21, T-19, T-20, T-22, T-31 |
| 3 | T-04, T-05, T-23 |

Вне волн (другие репозитории): T-09 (host), T-40, T-41, T-42 (ai-dotfiles).

## Сопоставление с доской и планом

| объект | покрытие | рекомендация (без действий) |
|---|---|---|
| context-init#4 / план idempotency | T-01..T-04 (`plan:Task 1..4`) | оставить #4 эпиком; Task 2 (T-02) — L, при исполнении резать на PR: porcelain/untracked → rename/submodule/symlink → паритет бэкендов; Task 4 (T-04) смешивает миграцию (C-03) и e2e-тест (C-01) — разделить |
| план: атомы других групп | IA-15 → Task 1; IA-08, IA-09, IB-04 → Task 3; B-04 → Task 4 | добавить в приёмку Task 3 сценарий IB-04 (`check --exit-code` после update до коммита) |
| context-init#3 | T-17 (⊂), T-24 (⊂), T-25 (⊂); hook — новая T-16 | разбить #3 на три issue: плагин, роли ci-mcp/LSP, ADR по метаданным 1С |
| context-init#5 | T-06 (=) | оставить; в описание добавить переиспользование `resolve_common_git_dir` |
| ai-dotfiles#10 | потребитель симптома #5 | связать как blocked by context-init#5, закрыть после T-06 |
| ai-dotfiles#4, #5, #6, #7, #8; planning#1 | не context-init | без изменений |
| новые задачи | 34 шт. с `board = new` | публиковать через `task-intake` по решению пользователя; первыми — T-38, T-07, T-10 (S, высокая польза) |

## Отброшено

### Отброшенные атомы

| атом | кластер | причина |
|---|---|---|
| IB-14 | C-33 | fixed: флаги есть в 0.5.1 (`pack --help`, `update --help`; toc — c1b999f); отказ давал бинарь 0.3.0 из PATH |

### Внутригрупповые дубли (задачи созданы, в вердикт не идут)

| кластер | документы | комментарий |
|---|---|---|
| C-04 | 2026-11-22-ai-dotfiles-vendor-mattpocock-session-report.md, 2026-11-22-kb-sync-nondeterministic-output.md | одна группа `INBOX` |
| C-05 | ai-dotfiles#10, context-init#5 | одна группа `BOARD` |
| C-06 | 2026-11-21-ai-dotfiles-github-tracker-grill-usage.md, 2026-11-21-ai-dotfiles-task-tracker-session-report.md | одна группа `INBOX` |
| C-07 | 2026-11-21-ai-dotfiles-task-tracker-session-report.md, 2026-11-22-ai-dotfiles-drift-false-positives.md | одна группа `INBOX` |
| C-08 | 2026-11-21-ai-dotfiles-task-tracker-session-report.md, 2026-11-22-ai-dotfiles-drift-false-positives.md, 2026-11-22-ai-dotfiles-rebuild-llm-config-adr-cli.md | одна группа `INBOX` |
| C-09 | 2026-11-21-ai-dotfiles-task-tracker-session-report.md, 2026-11-22-ai-dotfiles-rebuild-llm-config-adr-cli.md | одна группа `INBOX` |
| C-10 | 2026-11-22-ai-dotfiles-plugin-migration-report.md, 2026-11-22-ai-dotfiles-rebuild-llm-config-adr-cli.md | одна группа `INBOX` |
| C-11 | 2026-11-22-ai-dotfiles-plugin-migration-report.md, 2026-11-22-ai-dotfiles-vendor-mattpocock-session-report.md | одна группа `INBOX` |

Review Focus 3: `kb-sync-nondeterministic-output` и `drift-false-positives` разошлись по разным причинам (C-02, C-04, C-01) и сами по себе вердикт не подтверждают.

### Вне скоупа

- ai-dotfiles#4 (rtk redirect), #5 (close-task), #6 (review-package), #7 (генерация CLAUDE.md), #8 (бюджет скиллов), planning#1 (task pr) — не касаются context-init, атомов нет.
- Атомы-ограничения (P-21, S-11, S-12, S-13) не отброшены: вошли в задачи как ограничения приёмки (T-02, T-22, T-18, T-21).

## Приложение: атомы

| id | группа | ref | change |
|---|---|---|---|
| P-01 | PLAN | docs/superpowers/plans/2026-11-29-update-idempotency.md:9,35-75 plan:Task 1 | Switch both custom maps to BTreeMap with skip_serializing_if BTreeMap::is_empty |
| P-02 | PLAN | docs/superpowers/plans/2026-11-29-update-idempotency.md:7-9,79-162 plan:Task 2 | Compute deterministic SHA-256 over sorted rel_path:blob_sha of working-tree directory contents |
| P-03 | PLAN | docs/superpowers/plans/2026-11-29-update-idempotency.md:7,91,105,125 plan:Task 2 | Run git status with --untracked-files=all in status_porcelain_z |
| P-04 | PLAN | docs/superpowers/plans/2026-11-29-update-idempotency.md:7,90,100-102,140,268 plan:Task 2 | Exclude repo_prefix .context-init and AGENTS.md from root directory hash |
| P-05 | PLAN | docs/superpowers/plans/2026-11-29-update-idempotency.md:27,106 plan:Task 2 | Drop index-deleted entries from working-tree hash instead of checking exists |
| P-06 | PLAN | docs/superpowers/plans/2026-11-29-update-idempotency.md:28,107,144-146 plan:Task 2 | Remove orig_path and include new path only when not deleted in working tree |
| P-07 | PLAN | docs/superpowers/plans/2026-11-29-update-idempotency.md:29,109,127-130 plan:Task 2 | Hash special paths individually via git hash-object -- path; batch only safe paths |
| P-08 | PLAN | docs/superpowers/plans/2026-11-29-update-idempotency.md:9,20,127-137 plan:Task 2 | At most one batched hash-object --stdin-paths for dirty files; none for clean tracked files |
| P-09 | PLAN | docs/superpowers/plans/2026-11-29-update-idempotency.md:22,110,126,135 plan:Task 2 | Implement RFC 3174 SHA-1 git_blob_sha1 in git.rs over read_link bytes |
| P-10 | PLAN | docs/superpowers/plans/2026-11-29-update-idempotency.md:9,111,136 plan:Task 2 | Use read_head_commit_in_process for dirty submodules in dirty_blobs |
| P-11 | PLAN | docs/superpowers/plans/2026-11-29-update-idempotency.md:133 plan:Task 2 | Fall back to git rev-parse --show-prefix in unborn-HEAD branch of repo_snapshot |
| P-12 | PLAN | docs/superpowers/plans/2026-11-29-update-idempotency.md:112-113 plan:Task 2 | Add test with autocrlf true asserting dirty hash equals post-commit hash |
| P-13 | PLAN | docs/superpowers/plans/2026-11-29-update-idempotency.md:114-115,131 plan:Task 2 | Extend nested project test asserting blob_sha_for scoping and parity with SystemGitBackend::blob_sha |
| P-14 | PLAN | docs/superpowers/plans/2026-11-29-update-idempotency.md:92,157 plan:Task 2 | Delegate directory blob_sha to repo_snapshot blob_sha_for for byte-for-byte parity |
| P-15 | PLAN | docs/superpowers/plans/2026-11-29-update-idempotency.md:9,173-238 plan:Task 3 | Short-circuit fresh in check_subsystem_staleness_cached when valid hex commit and blob matches current |
| P-16 | PLAN | docs/superpowers/plans/2026-11-29-update-idempotency.md:21,30,194-198,208 plan:Task 3 | Require is_hex_sha on recorded_commit; empty or invalid gives stale and never reaches git |
| P-17 | PLAN | docs/superpowers/plans/2026-11-29-update-idempotency.md:9,254-305 plan:Task 4 | Add migrate_legacy_dir_blob_sha upgrading only source.blob_sha to 64-hex for clean directories |
| P-18 | PLAN | docs/superpowers/plans/2026-11-29-update-idempotency.md:31,264-266,291 plan:Task 4 | Migrate only when is_dir_clean and native tree SHA matches the card; dirty stays stale |
| P-19 | PLAN | docs/superpowers/plans/2026-11-29-update-idempotency.md:267-268 plan:Task 4 | Add test: update, commit, update again leaves clean git status and fresh cards |
| P-20 | PLAN | docs/superpowers/plans/2026-11-29-update-idempotency.md:269-276 plan:Task 4 | Add cli test: init, edit, update, check, commit, new dir, update, check exit 0, stale detection |
| P-21 | PLAN | docs/superpowers/plans/2026-11-29-update-idempotency.md:18-19 | Do not alter OKF schema or remove source.commit_sha; keep staleness independent of L0_index.json |
| P-22 | PLAN | docs/superpowers/plans/2026-11-29-update-idempotency.md:23,315-329 plan:Task 4 | Run mise test, lint, fmt check, then context-init update --compact --prune and mise check |
| S-01 | SPEC | docs/superpowers/specs/2026-11-29-symbol-graph-design.md:11-13,24 | Добавить нативный SymbolGraph с рёбрами Calls, Imports, Implements, References |
| S-02 | SPEC | specs/2026-11-29-symbol-graph-design.md:23,200-227 | Добавить extract_references (RawImport, UnresolvedRef) в Rust, Brace, BSL адаптеры, pure-Rust без C-зависимостей |
| S-03 | SPEC | specs/2026-11-29-symbol-graph-design.md:24,58,187-193 | Двухфазный резолвер с 5 уровнями confidence и флагом ambiguous; MAX_AMBIGUOUS_TARGETS ограничивает кандидатов |
| S-04 | SPEC | specs/2026-11-29-symbol-graph-design.md:25,57,229-242 | Общий graph_v1.json по common_repo_hash с worktree-оверлеем по (len, modified_nanos) и sha256; холодно меньше 150 мс, тёплый меньше 30 мс |
| S-05 | SPEC | specs/2026-11-29-symbol-graph-design.md:26,56,246-270 | Один инструмент context_graph(mode callers, callees, impact) с фильтрами, пагинацией и телеметрией |
| S-06 | SPEC | specs/2026-11-29-symbol-graph-design.md:26,272-274 | Добавить команду context-init graph с флагами mode, file, depth, min-confidence, cursor |
| S-07 | SPEC | specs/2026-11-29-symbol-graph-design.md:27,198 | Реализовать subsystem_edges(min_confidence) с группировкой по парам (from, to) |
| S-08 | SPEC | specs/2026-11-29-symbol-graph-design.md:25,45,242 | Хранить кэш только в StoragePaths::cache_dir, запись атомарно temp+rename, git status чист |
| S-09 | SPEC | specs/2026-11-29-symbol-graph-design.md:46 | Использовать BTreeMap/BTreeSet и стабильную сортировку во всех коллекциях графа |
| S-10 | SPEC | specs/2026-11-29-symbol-graph-design.md:47,316 | Отклонять .., NUL и симлинки вне корня; ограничить обход через ScopeFilter |
| S-11 | SPEC | specs/2026-11-29-symbol-graph-design.md:40-41 | Не менять CURRENT_L0_SCHEMA_VERSION=4 и L0_index.json; данные графа в L0 не включать |
| S-12 | SPEC | specs/2026-11-29-symbol-graph-design.md:13,31-34 | Не добавлять rusqlite, tree-sitter, Node.js, фоновый watch; инкрементальная валидация по stat и sha256 |
| S-13 | SPEC | specs/2026-11-29-symbol-graph-design.md:35-36,56 | Не добавлять codegraph_dead_code и codegraph_files; ограничиться одним context_graph |
| S-14 | SPEC | specs/2026-11-29-symbol-graph-design.md:307-311 | Юнит-тесты цепочки tier, ambiguous для new/run/build, цикл взаимной рекурсии, регистронезависимый BSL |
| S-15 | SPEC | specs/2026-11-29-symbol-graph-design.md:312-314 | Тесты двух worktree: общий graph_v1.json, cache hit, локальный перепарсинг при чистом git status |
| S-16 | SPEC | specs/2026-11-29-symbol-graph-design.md:315-316 | Тесты трёх режимов, пагинации cursor, отклонения traversal, OperationalSignal и EfficiencySignal |
| S-17 | SPEC | specs/2026-11-29-symbol-graph-design.md:317-318 | Замерить на context-init: холодная сборка меньше 150 мс, тёплый запрос в новом worktree меньше 30 мс |
| S-18 | SPEC | specs/2026-11-29-symbol-graph-design.md:227,324 | Default-реализация, дооснащение в Волне 1/3 или по усмотрению исполнителя |
| S-19 | SPEC | specs/2026-11-29-symbol-graph-design.md:301 | Обновить AGENTS.md в Волне 3 с описанием context_graph |
| S-20 | SPEC | specs/2026-11-29-symbol-graph-design.md:37-38 | Волна P1: context_explore(task) и генерация PreToolUse hook в src/cli/setup |
| S-21 | SPEC | specs/2026-11-29-symbol-graph-design.md:39 | Волна P2: вынести commit_sha из L1-карточек |
| IA-01 | INBOX | 2026-11-21-ai-dotfiles-github-tracker-grill-usage.md:§3.1,§4.1 | Передавать субагентам rtk context-init pack subsystem --toc/--files вместо rg; подставлять подсистему при dispatch code-scout |
| IA-02 | INBOX | 2026-11-21-ai-dotfiles-github-tracker-grill-usage.md:§3.2 | Снизить трение: дешёвый путь вызова context-init без предварительной загрузки схем |
| IA-03 | INBOX | 2026-11-21-ai-dotfiles-github-tracker-grill-usage.md:§4.2 | Добавить индекс links.toml (target - source - subsystem) для ответов о путях хоста |
| IA-04 | INBOX | 2026-11-21-ai-dotfiles-github-tracker-grill-usage.md:§1,§3.4,§4.3 | Кросс-репо поиск по .agents/skills и AGENTS.md репо из workspace |
| IA-05 | INBOX | 2026-11-21-ai-dotfiles-github-tracker-grill-usage.md:§4.4 | Добавить CLI-команду быстрого поиска где определено X |
| IA-06 | INBOX | 2026-11-21-ai-dotfiles-task-tracker-session-report.md:§7 | Добавить счётчик токенов, сэкономленных pack-ом, в сессии |
| IA-07 | INBOX | 2026-11-21-ai-dotfiles-task-tracker-session-report.md:§4.1,§6; 2026-11-21-ai-dotfiles-github-tracker-grill-usage.md:§5 | Не удалять карточки при отсутствии пути из-за worktree; печатать список удаляемого и причину перед фиксацией |
| IA-08 | INBOX | 2026-11-21-ai-dotfiles-task-tracker-session-report.md:§4.2,§6 | Считать stale по хэшу содержимого источников или фиксировать проверено на коммите X; исключить docs из drift |
| IA-09 | INBOX | 2026-11-22-ai-dotfiles-drift-false-positives.md:§3,§6,§7 | Перештамповывать commit_sha и blob_sha всех карточек при update, в том числе без изменения тела |
| IA-10 | INBOX | 2026-11-21-ai-dotfiles-task-tracker-session-report.md:§4.3,§6; 2026-11-22-ai-dotfiles-drift-false-positives.md:§1,§5 | Убрать дубль бинаря; context-init doctor предупреждает о дублях бинарей в PATH |
| IA-11 | INBOX | 2026-11-22-ai-dotfiles-drift-false-positives.md:§1,§3,§6; 2026-11-21-ai-dotfiles-task-tracker-session-report.md:§4.3 | При generator новее running печатать единственную ошибку upgrade binary, подавлять untracked/stale, не рекомендовать update |
| IA-12 | INBOX | 2026-11-21-ai-dotfiles-task-tracker-session-report.md:§4.5,§6 | Выводить список id устаревших подсистем в check --compact |
| IA-13 | INBOX | 2026-11-21-ai-dotfiles-task-tracker-session-report.md:§4.4,§6 | Добавить check --budget или update --dry-run с прогнозом размера корневого AGENTS.md |
| IA-14 | INBOX | 2026-11-21-ai-dotfiles-task-tracker-session-report.md:§4.5,§6 | Добавить режим сборки KB по HEAD или индексу |
| IA-15 | INBOX | 2026-11-22-kb-sync-nondeterministic-output.md:Симптом,Предложения | Сортировать задачи по имени или использовать BTreeMap в L0_index.json и cli/commands.md |
| IA-16 | INBOX | 2026-11-22-kb-sync-nondeterministic-output.md:Симптом,Предложения | Не вызывать LLM-enrichment для подсистем с неизменным blob_sha или commit_sha |
| IB-01 | INBOX | 2026-11-22-ai-dotfiles-plugin-migration-report.md:57-65 | Добавить субкоманду context-init hook с резолвом подсистемы файла и трекингом сессии |
| IB-02 | INBOX | 2026-11-22-ai-dotfiles-plugin-migration-report.md:67-72 | Добавить setup --plugin с каноническим шаблоном и marketplace.json в репозитории |
| IB-03 | INBOX | 2026-11-22-ai-dotfiles-plugin-migration-report.md:74-83; 2026-11-22-ai-dotfiles-rebuild-llm-config-adr-cli.md:122 | Ввести min_subsystem_files или min_subsystem_tokens, мелкие файлы оставлять в родителе |
| IB-04 | INBOX | 2026-11-22-ai-dotfiles-plugin-migration-report.md:85-91; 2026-11-22-ai-dotfiles-rebuild-llm-config-adr-cli.md:118,135; 2026-11-22-ai-dotfiles-vendor-mattpocock-session-report.md:24,61-64,76-77 | Разделить дрейф базы и git_stale, git_stale проверять отдельным флагом |
| IB-05 | INBOX | 2026-11-22-ai-dotfiles-plugin-migration-report.md:93-97; 2026-11-22-ai-dotfiles-vendor-mattpocock-session-report.md:41-47,72-73 | Заполнять бюджет сжатым кодом центральных файлов, остальные давать в TOC |
| IB-06 | INBOX | 2026-11-22-ai-dotfiles-vendor-mattpocock-session-report.md:18,46,74-75 | Извлекать export def и def из .nu и функции из .sh как символы TOC |
| IB-07 | INBOX | 2026-11-22-ai-dotfiles-vendor-mattpocock-session-report.md:53-55,70-71 | Поднять порог прямого чтения в правиле до 150-200 строк |
| IB-08 | INBOX | 2026-11-22-ai-dotfiles-vendor-mattpocock-session-report.md:19,22,49-51 | Пагинировать или ограничивать размер вывода pack --files с курсором |
| IB-09 | INBOX | 2026-11-22-ai-dotfiles-vendor-mattpocock-session-report.md:57-59,78-79 | Не перегенерировать подсистемы с неизменными хэшами исходников |
| IB-10 | INBOX | 2026-11-22-ai-dotfiles-rebuild-llm-config-adr-cli.md:57,128 | Не вызывать LLM в dry-run либо предупреждать о загрузке модели |
| IB-11 | INBOX | 2026-11-22-ai-dotfiles-rebuild-llm-config-adr-cli.md:59,129,143 | Выводить список подсистем без описания с причиной (таймаут, пусто, ошибка) |
| IB-12 | INBOX | 2026-11-22-ai-dotfiles-rebuild-llm-config-adr-cli.md:24,76-79,130 | Показывать файл-источник каждого ключа и предупреждать о LLM disabled |
| IB-13 | INBOX | 2026-11-22-ai-dotfiles-rebuild-llm-config-adr-cli.md:24,28,131 | Документировать формат алиаса и назначение --deep в --help и config init |
| IB-14 | INBOX | 2026-11-22-ai-dotfiles-rebuild-llm-config-adr-cli.md:115-116,132 | Согласовать CLI, skill и документацию по флагам --toc и --prune |
| IB-15 | INBOX | 2026-11-22-ai-dotfiles-rebuild-llm-config-adr-cli.md:86-93,107,133 | Генерировать ADR из docs/adr либо не создавать, добавить флаг отключения |
| IB-16 | INBOX | 2026-11-22-ai-dotfiles-rebuild-llm-config-adr-cli.md:95-103,134 | Извлекать задачи из mise.toml и package.json либо не создавать пустой файл |
| IB-17 | INBOX | 2026-11-22-ai-dotfiles-rebuild-llm-config-adr-cli.md:117 | Описать или показывать все категории счётчиков check |
| IB-18 | INBOX | 2026-11-22-ai-dotfiles-rebuild-llm-config-adr-cli.md:120,148 | Проверить и обеспечить соблюдение touch_agents_md=false |
| IB-19 | INBOX | 2026-11-22-ai-dotfiles-rebuild-llm-config-adr-cli.md:121,136 | Понижать вес подсистем tests или добавить фильтр kind code или tests |
| IB-20 | INBOX | 2026-11-22-ai-dotfiles-rebuild-llm-config-adr-cli.md:137 | Поддержать [scope] exclude в глобальном конфиге с наследованием |
| IB-21 | INBOX | 2026-11-22-ai-dotfiles-rebuild-llm-config-adr-cli.md:15,119 | Оставить один бинарь context-init в PATH |
| IB-22 | INBOX | 2026-11-22-ai-dotfiles-plugin-migration-report.md:33-35 | Добавить проход merge deep --strategy=overwrite в scripts/setup/agents.nu |
| B-01 | BOARD | context-init#3 | Оформить плагин: plugin.json, .mcp.json для ci-mcp, скиллы, хуки SessionStart и PostToolUse для актуализации knowledge |
| B-02 | BOARD | context-init#3 | Явно указать: ci-mcp для поиска подсистемы и контекста, LSP для навигации по символам и типам |
| B-03 | BOARD | context-init#3 | Рассмотреть узкий микро-LSP только для 1С-метаданных и валидации ссылок в сгенерированных knowledge-файлах |
| B-04 | BOARD | context-init#4 | Сделать повторный update идемпотентным; тест сценария: изменить, update, commit, update, пустой git diff |
| B-05 | BOARD | context-init#5, ai-dotfiles#10 | В worktree брать имя как basename родителя git rev-parse --git-common-dir; добавить тест на временном worktree |
