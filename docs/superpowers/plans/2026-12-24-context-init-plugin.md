# context-init как внешний плагин: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

Context packed: src_cli_hook, src_cli_setup, crates_ci-core_telemetry

**Goal:** бинарник `context-init` подсказывает агенту команду в момент полного чтения большого файла, пишет локальную телеметрию обходов, а репозиторий ставится как плагин в Claude Code и Antigravity.

**Architecture:** решения и тексты живут в бинарнике (`hook guard`, `hook session-start`, `hook subagent-start`); плагин — манифесты, хуки и обёртка `hooks/run.sh`, которая гасит любой сбой. Тексты для всех получателей собираются из одной таблицы команд в `ci-core`. Телеметрия обходов лежит в отдельном каталоге, чтобы старые бинарники её не читали.

**Tech Stack:** Rust (существующие крейты, новых зависимостей нет), POSIX sh, JSON-манифесты, GitHub Actions.

**Spec:** `docs/superpowers/specs/2026-12-24-context-init-plugin-design.md` (далее «дизайн»). Этапы и даты: `docs/superpowers/results/2026-12-24-plugin-rollout.md`.

## Границы плана

План закрывает шаг 4 (пробы), шаг 5 (бинарник) и файлы плагина для шага 7.

| Вне плана | Где |
|---|---|
| Шаги 1–3: PR #80 и #102, `update` в семи репозиториях, М1 | действия по rollout, кода нет |
| Шаг 6: опыты с хуком и скиллом (дизайн, 7 и 8) | отдельный план после фазы 0: набор задач зависит от результатов проб |
| Шаг 8: установка по README в контейнере Linux | проверка после шага 7, кода нет |
| Шаги 9–10: переход хоста, М2 | план в репозитории `ai-dotfiles` |
| Правка #20 и закрытие #30 | сделано 2026-12-24 |

## Global Constraints

- Новых зависимостей нет. ОС: Linux и Windows с Git Bash; macOS не поддерживается.
- **Нейтральность:** CI запрещает подстроку `1c` (и с кириллической «с») в `crates/`, `src/`, `tests/`, без учёта регистра. Hex-хеши и записанные образцы её легко содержат: хеши хранить десятичными `u64`, идентификаторы в образцах заменять на `sess-a`, `agent-a`.
- `guard` никогда не выводит слово `allow`. «Молчит» = пустой stdout и код 0.
- Сбой разбора, конфига, базы или записи телеметрии не меняет код выхода хука: всегда 0.
- Тексты для агента — на английском. `rtk ` ставится, только если `rtk` есть в PATH; в `AGENTS.md`, `SERVER_INSTRUCTIONS` и скилле — никогда.
- Antigravity CLI (`agy`) не запускать нигде. Всё, что касается приложения Antigravity, делает пользователь по инструкции.
- Запуск `claude -p` — только после «да» пользователя.
- Тесты пишут данные только во временный каталог (`Sandbox` задаёт `XDG_DATA_HOME`).
- Бюджет хука: p95 ≤ 50 мс на репозитории с 3000 файлов.
- TDD; Conventional Commits; каждая фаза — отдельный worktree и PR; задачи в GitHub заводятся через `task create` после «да».

**Порядок слияния**

| Что | Когда сливать | Почему |
|---|---|---|
| Фазы 1 и 2 | после шага 1 (релиз v0.10.0) | иначе недоделанный код попадёт в PR #102 |
| Фаза 3 | после закрытия М1 | меняет `AGENTS.md` и инструкции MCP, то есть условия замера |
| Фаза 4 | после релиза бинарника (шаг 7) | агенты берут плагин из `main` |

До закрытия М1 не выполнять `mise run install` с кодом этого плана: пробы и опыты запускают `target/release/context-init` по полному пути.

## Review Focus

1. Путь с пробелом, кавычкой, запятой или `[` в имени: команда из ответа выполняется как есть. → задача 5
2. Агент стоит не в корне проекта или читает файл соседнего репозитория: команда указывает верный корень, а не текущий каталог. → задача 5
3. MCP с `--require-path` получает `path: "."`: рабочий каталог там — сам плагин, ответ чужой картой недопустим. → задача 9
4. Конфиг пользователя битый: полное чтение проходит, код 0, запрет чтения базы остаётся. → задача 5
5. `setup antigravity --remove`, когда блок в `~/.gemini/GEMINI.md` ещё нужен Gemini CLI: блок остаётся и назван в выводе. → задача 10

## Файлы

| Файл | Ответственность |
|---|---|
| `crates/ci-core/src/guidance.rs` | таблица команд и сборка текстов |
| `crates/ci-core/src/telemetry/navigation.rs` | событие `navigation`, запись, чтение, раздел отчёта |
| `crates/ci-core/src/config.rs` | секция `[hooks.*]` |
| `src/cli/hook/mod.rs` | аргументы, stdin, вывод, старый `pre-tool-use` |
| `src/cli/hook/event.rs` | вход обоих агентов → `ToolEvent` |
| `src/cli/hook/shell.rs` | разбор shell-команды |
| `src/cli/hook/target.rs` | путь, база, подсистема (перенос из `hook.rs`) |
| `src/cli/hook/guard.rs` | решение и текст ответа |
| `src/cli/hook/record.rs` | решение → события телеметрии |
| `src/cli/subsystems.rs` | команда `subsystems` |
| `src/cli/setup/remove.rs` | `setup --remove` |
| `tests/support/mod.rs`, `tests/hook.rs`, `tests/plugin_files.rs` | общий `Sandbox`, тесты хуков, тесты файлов плагина |
| `tests/fixtures/hooks/{claude,antigravity}/*.json` | записанные образцы входа |

---

## Фаза 0. Пробы (шаг 4)

### Task 1: Записать входы хуков обоих агентов

**Files:**
- Create: `scripts/probes/recorder-plugin/` (`.claude-plugin/plugin.json`, `hooks/hooks.json`, `.antigravity-plugin/plugin.json`, `hooks.json`, `record.sh`)
- Create: `scripts/probes/06-hook-payloads.md` (инструкция пользователю)
- Create: `tests/fixtures/hooks/claude/*.json`, `tests/fixtures/hooks/antigravity/*.json`
- Create: `docs/superpowers/results/2026-12-24-plugin-probes.md`

**Interfaces:**
- Produces: образцы `read_whole`, `read_range`, `shell`, `search`, `edit`, `mcp`, а также `subagent_read` для каждого агента. По ним задача 3 сверяет имена полей.

- [ ] **Step 1: `record.sh`.** Сохраняет stdin в `${TMPDIR:-/tmp}/context-init-probe/<наносекунды>.json`, ничего не печатает, код 0. Если stdin содержит `PROBE_DENY`, печатает отказ в формате агента (аргумент `claude` или `agy`) с причиной `probe reason 7391`. Matcher'ы — из дизайна, 5.3. В манифестах объявить и MCP-сервер, как в разделе 4 дизайна, с полным путём к `target/release/context-init`; для Antigravity пока `mcp` без флага.
- [ ] **Step 2: Проверить локально.** `echo '{"a":1}' | sh scripts/probes/recorder-plugin/record.sh claude; echo $?` → пустой вывод, `0`, файл создан.
- [ ] **Step 3: СТОП, «да» пользователя на `claude -p`.** Затем чистый профиль (`CLAUDE_CONFIG_DIR` во временном каталоге) и `claude --plugin-dir scripts/probes/recorder-plugin -p '…'` с заданием: главный агент и субагент читают, ищут, правят, читают файл `PROBE_DENY.txt`.
- [ ] **Step 4: Пользователь выполняет `06-hook-payloads.md` в приложении Antigravity.** Инструкция: симлинк каталога плагина в `~/.gemini/config/plugins/context-init-probe`, перезапуск, готовые промпты, удаление симлинка.
- [ ] **Step 5: Записать ответы в `2026-12-24-plugin-probes.md`,** по строке «да / нет / поле» на агента:

| Вопрос | От чего зависит |
|---|---|
| Хук сработал внутри субагента; `probe reason 7391` дошла до модели | нет → работа по этому агенту останавливается, решает пользователь |
| Пустой stdout оставляет обычный запрос разрешения | нет → то же |
| Имена полей: путь, диапазон, команда, каталог команды, имя MCP-инструмента | задача 3 |
| Чем субагент отличается от главного агента; есть ли тип | поля `agent_role`, `agent_type` |
| `${CLAUDE_PROJECT_DIR}` раскрывается в `mcpServers.args`; рабочий каталог MCP в Antigravity | задача 12 |
| Два хука на `Read` (наш и token-optimizer): отказ один и доходит до модели | дизайн, 13 |

- [ ] **Step 6: Обезличить образцы.** Корень → `/repo`, идентификаторы → `sess-a`, `agent-a`; тексты промптов удалить. Проверка: `rtk rg -i '1[cс]|gidragir|/home/' tests/fixtures/hooks` ничего не находит.
- [ ] **Step 7: Commit** `test(hook): record hook payloads of claude code and antigravity`

---

## Фаза 1. `guard` (PR 1)

### Task 2: Таблица команд

**Files:**
- Create: `crates/ci-core/src/guidance.rs`; Modify: `crates/ci-core/src/lib.rs`

**Interfaces:**
- Produces:

```rust
pub struct CommandDoc {
    pub name: &'static str,        // "search", "subsystems", "pack-toc", "pack-files", "pack-compress", "graph", "check"
    pub cli: &'static str,         // без префикса rtk: `context-init pack <subsystem_id> --toc`
    pub mcp: Option<&'static str>, // `context_pack {"path":"<repo_root>","subsystem_id":"<id>","mode":"toc"}`
    pub purpose_en: &'static str,
    pub purpose_ru: &'static str,
}
pub const COMMANDS: &[CommandDoc];
pub fn command(name: &str) -> &'static CommandDoc;   // паника на незнакомом имени
pub fn cli_line(name: &str, rtk: bool) -> String;    // с префиксом "rtk ", если rtk
pub fn knowledge_deny_text(rtk: bool) -> String;
pub fn large_file_text(lines: usize, subsystem_id: &str, command: &str) -> String;
pub fn subagent_start_text(rtk: bool) -> String;
```

- [ ] **Step 1: Падающие тесты**

```rust
assert_eq!(large_file_text(755, "src_cli_hook", "context-init pack src_cli_hook --toc --files src/cli/hook.rs"),
  "755 lines, subsystem src_cli_hook. Outline with line numbers: context-init pack src_cli_hook --toc --files src/cli/hook.rs. Then read the range you need.");
assert_eq!(cli_line("pack-toc", true), "rtk context-init pack <subsystem_id> --toc");
assert_eq!(subagent_start_text(false).lines().count(), 3);
// COMMANDS: имена уникальны, ни одно поле cli/mcp не содержит "rtk"
// knowledge_deny_text(false) не содержит "rtk", содержит команды search и pack-toc
```

- [ ] **Step 2:** `rtk cargo nextest run -p ci-core guidance` → FAIL (модуля нет)
- [ ] **Step 3: Реализовать.** Три строки `subagent_start_text`: база есть; как найти подсистему (`search`); оглавление файла, затем диапазон. Карты подсистем нет.
- [ ] **Step 4:** та же команда → PASS
- [ ] **Step 5: Commit** `feat(core): add a single table of agent-facing commands`

### Task 3: Разбор событий и правка `pre-tool-use`

**Files:**
- Create: `src/cli/hook/{mod,event,target}.rs` из `src/cli/hook.rs` (перенос без изменения поведения)
- Create: `tests/support/mod.rs` (перенести `Sandbox`, `run_with_stdin`, `stdout`, `stderr` из `tests/cli.rs`), `tests/hook.rs`
- Modify: `tests/cli.rs` (`mod support;`, тесты `cli_hook_*` переезжают в `tests/hook.rs`)

**Interfaces:**
- Consumes: образцы задачи 1.
- Produces:

```rust
pub(super) enum Agent { Claude, Antigravity }
pub(super) enum AgentRole { Main, Subagent, Unknown }
pub(super) enum ToolAction {
    Read { path: String, whole: bool },
    Shell { command: String, cwd: Option<PathBuf> },
    Search, Edit { path: String }, Navigation, Other,
}
pub(super) struct ToolEvent {
    pub agent: Agent, pub session: Option<String>, pub subagent: Option<String>,
    pub role: AgentRole, pub agent_type: Option<String>,
    pub cwd: Option<PathBuf>, pub action: ToolAction,
}
pub(super) fn parse_event(raw: &str, agent: Agent) -> Option<ToolEvent>;
```

- [ ] **Step 1: Перенести код и `Sandbox`,** `rtk cargo nextest run` по `cli_hook` → PASS без правки тестов. Commit `refactor(hook): split the hook module`.
- [ ] **Step 2: Падающие тесты.** `event.rs`: по тесту на каждый образец из `tests/fixtures/hooks/**` с ожидаемым `ToolEvent`. Обязательные случаи: `Read` без `offset`/`limit` → `whole: true`, с любым из них → `false`; `agent_id` во входе Claude → `Subagent`; `mcp__context-init__context_pack` и `mcp__plugin_context-init_context-init__context_pack` → `Navigation`; `…__context_check` и `…__context_update` → `Other`; Antigravity без признака роли → `Unknown`; пустой и битый JSON → `None`.
- [ ] **Step 3: Падающий тест на `pre-tool-use`** в `tests/hook.rs`: `Bash` с `rm -rf ./x` в формате Claude → в выводе нет `permissionDecision`; чтение файла подсистемы → `additionalContext` есть, `permissionDecision` нет; чтение базы → `deny`, как раньше. Прежние проверки `permissionDecision == "allow"` заменить. Формат Antigravity не меняется.
- [ ] **Step 4:** `rtk cargo nextest run -E 'test(hook)'` → FAIL
- [ ] **Step 5: Реализовать.** Навигация — `context_pack`, `context_search`, `context_get_subsystem`, `context_get_subsystems`. Тексты `pre-tool-use` взять из `guidance` (зашитый `rtk` уходит).
- [ ] **Step 6:** та же команда → PASS
- [ ] **Step 7: Commit** `fix(hook): stop granting permission from pre-tool-use`

### Task 4: Разбор shell-команды

**Files:**
- Create: `src/cli/hook/shell.rs` (тесты в том же файле)

**Interfaces:**
- Produces:

```rust
pub(super) enum ShellOp {
    Read { path: String, cwd: Option<String>, whole: bool }, // cwd — из предшествующих `cd`
    Search,
    Navigation,
}
/// None — команду не удалось разобрать надёжно.
pub(super) fn parse_shell(command: &str) -> Option<Vec<ShellOp>>;
```

- [ ] **Step 1: Падающий табличный тест**

| Команда | Результат |
|---|---|
| `cat a.rs`; `cat -n a.rs`; `bat a.rs`; `rtk cat a.rs`; `rtk read a.rs`; `rtk read -n a.rs` | `Read a.rs whole` |
| `cat a.rs b.rs` | два `Read whole` |
| `cd src && cat a.rs`; `cd src; cat a.rs` | `Read a.rs`, `cwd: src`, whole |
| `cd a && cd b && cat c.rs` | `cwd: a/b` |
| `cat 'my file.rs'`; `cat my\ file.rs` | путь `my file.rs`, whole |
| `sed -n '10,40p' a.rs`; `head -50 a.rs`; `tail -n 5 a.rs`; `bat -r 1:50 a.rs`; `rtk read --head-lines 50 a.rs`; `rtk read -m 80 a.rs` | `Read a.rs`, не whole |
| `cat a.rs \| head -20`; то же с `tail`, `rg x`, `grep x`, `sed -n 1,5p` | `Read a.rs`, не whole |
| `rg foo src`; `rtk rg foo`; `grep -rn foo .`; `git grep foo` | `Search` |
| `context-init pack x --toc`; `rtk context-init search "a b"`; `context-init graph f`; `context-init subsystems` | `Navigation` |
| `context-init update .`; `rm -rf ./x`; `cargo test` | пустой список |
| `cat a.rs > b.rs` | пустой список: содержимое агенту не приходит |
| `cat $F`; `cat $(ls)`; `` cat `ls` ``; `cat <<EOF`; `cat a.rs \| python3 x.py`; `for f in *; do cat $f; done`; `cat 'a.rs` | `None` |

- [ ] **Step 2:** `rtk cargo nextest run -E 'test(shell)'` → FAIL
- [ ] **Step 3: Реализовать** один проход токенизатора (кавычки, `\`, операторы `;`, `&&`, `||`, `|`, перевод строки, `>`), затем классификацию сегментов. Подстановки, heredoc, скобки, glob в пути чтения и незнакомая команда после `|` → `None`.
- [ ] **Step 4:** та же команда → PASS
- [ ] **Step 5: Commit** `feat(hook): recognize whole-file reads in shell commands`

### Task 5: Конфиг и решение `guard`

**Files:**
- Modify: `crates/ci-core/src/config.rs` (`Config`, `PartialConfig`, `apply_partial`, шаблон `config init`)
- Create: `src/cli/hook/guard.rs`; Modify: `src/cli/hook/mod.rs`, `src/cli/hook/target.rs`
- Test: `tests/hook.rs`, тесты в `config.rs`

**Interfaces:**
- Consumes: `parse_event`, `parse_shell`, `large_file_text`, `knowledge_deny_text`.
- Produces:

```rust
// ci-core::config
pub enum GuardMode { Deny, Hint, Off }                       // "deny" | "hint" | "off", по умолчанию Off
pub struct HarnessHookConfig { pub guard: GuardMode, pub min_lines: usize } // min_lines = 200
pub struct HooksConfig { pub claude_code: HarnessHookConfig, pub antigravity: HarnessHookConfig } // [hooks.claude-code]
// Config.hooks: HooksConfig

// src/cli/hook/guard.rs
pub(super) enum Verdict { Silent, Hint(String), Deny(String) }
pub(super) struct Access {                                   // одно обращение, вход для телеметрии
    pub action: NavAction, pub rel_path: Option<String>,
    pub lines: Option<usize>, pub covered: bool, pub decision: NavDecision,
}
pub(super) struct Outcome { pub verdict: Verdict, pub accesses: Vec<Access> }
pub(super) fn decide(event: &ToolEvent, ctx: &GuardContext) -> Outcome;
pub(super) struct GuardContext { pub config: Config, pub kb: Option<ProjectKnowledgeBase>, pub rtk: bool }
```

`NavAction` и `NavDecision` объявить здесь, в задаче 7 они переезжают в `ci-core`. CLI: `context-init hook guard --harness claude|agy`.

Значение по умолчанию — `off` для обоих агентов: режим включает задача 14 по итогам опыта. Опыт и тесты задают режим через `CONTEXT_INIT_CONFIG`.

- [ ] **Step 1: Падающие тесты конфига.** `[hooks.claude-code] guard = "deny"` + `min_lines = 300` читаются; незнакомое поле в секции — ошибка; без секции `Off` и `200`; `config show` показывает источник ключа `hooks.claude-code.guard`.
- [ ] **Step 2: Падающие тесты решения,** по тесту на строку, каждый для обоих агентов. Проект: `Sandbox` с базой, `src/api/big.rs` 201 строка, `src/api/edge.rs` 200 строк, `big.md` 500 строк.

| Вход | `deny` | `hint` Claude | `hint` Antigravity | `off` |
|---|---|---|---|---|
| `Read big.rs`; `cat src/api/big.rs`; `cd src/api && cat big.rs` | deny, `large_file_text(201, …)` | `additionalContext` с тем же текстом | молчит | молчит |
| `Read big.rs` с диапазоном; `sed -n '1,50p'` | молчит | молчит | молчит | молчит |
| `edge.rs`; `big.md`; файл вне репозитория; новый файл не из базы | молчит | молчит | молчит | молчит |
| `Read` карточки базы, в том числе с диапазоном; `cat .context-init/knowledge/L0_index.md` | deny, `knowledge_deny_text` | то же | то же | то же |
| `rg x .context-init/knowledge`; `git log -- .context-init/knowledge`; `sed -n 1,5p` по базе | молчит | молчит | молчит | молчит |
| `rm -rf ./x`; `cat $F`; пустой stdin; битый JSON | молчит | молчит | молчит | молчит |

Дополнительно: ни один вывод таблицы не содержит `allow`; `cat small.rs big.rs` → отказ про `big.rs`; повтор того же чтения → тот же ответ.

- [ ] **Step 3: Падающие тесты из Review Focus.**
  - `guard_command_runs_for_odd_paths`: файлы `src/my file.rs`, `src/it's.rs`, `src/[id].ts` по 201 строке. Команду из ответа выполнить через `sh -c` в каталоге события: код 0, в выводе есть символ файла. Файл `src/a,b.rs`: команда без `--files`, код 0.
  - `guard_command_names_the_right_root`: событие с `cwd` в подкаталоге и в соседнем проекте. Команда содержит корень позиционным аргументом (`context-init pack <id> <root> --toc --files …`) и выполняется из этого `cwd` с кодом 0.
  - `guard_survives_a_broken_config`: `guard = 5` в глобальном конфиге → `cat big.rs` молчит, чтение базы — deny, код 0.
- [ ] **Step 4:** `rtk cargo nextest run -E 'test(guard) or test(hooks_config)'` → FAIL
- [ ] **Step 5: Реализовать.**
  - Файл кода — тот, для которого `lang::adapter_for_path` возвращает адаптер: без адаптера оглавление пустое, и отказ вёл бы в тупик.
  - Учтён в базе — точное совпадение с `files`, `entrypoints` или `key_files`. Запасной поиск по каталогу из `resolve_subsystem_for_rel_path` здесь не годится: вынести точную часть в `exact_subsystem(index: &L0Index, rel: &str) -> Option<&str>`.
  - Порог строгий: `lines > min_lines`. Корень в команду добавляется, если нормализованный `cwd` не равен корню проекта.
  - Вывод Claude: `hookSpecificOutput` с `permissionDecision: "deny"` и `permissionDecisionReason` либо только `additionalContext`. Antigravity: `{"decision":"deny","reason":…}`.
- [ ] **Step 6:** та же команда → PASS
- [ ] **Step 7: Бюджет.** Тест `guard_p95_under_50ms_on_3000_files` с `#[ignore]`: 3000 файлов, 100 запусков бинарника. `rtk cargo nextest run --release --run-ignored only -E 'test(guard_p95)'` → PASS; число записать в описание PR.
- [ ] **Step 8: Commit** `feat(hook): add guard for whole reads of large files`

### Task 6: `session-start` и `subagent-start`

**Files:**
- Modify: `src/cli/hook/mod.rs`; Test: `tests/hook.rs`

- [ ] **Step 1: Падающие тесты.** `hook session-start --harness claude` → пустой stdout, код 0, в проекте с базой и без. `hook subagent-start --harness claude` в проекте с базой → `hookSpecificOutput.hookEventName == "SubagentStart"`, `additionalContext == subagent_start_text(rtk)`; без базы → пусто. Незнакомое событие `hook nope` → код 2 (на этом держится `run.sh`).
- [ ] **Step 2:** `rtk cargo nextest run -E 'test(session_start) or test(subagent_start)'` → FAIL
- [ ] **Step 3: Реализовать.** `subagent-start` пометить `#[command(hide = true)]`: это кандидат, решает опыт.
- [ ] **Step 4:** та же команда → PASS; затем `rtk mise run ship` → все этапы зелёные
- [ ] **Step 5: Commit** `feat(hook): add session-start and subagent-start events`, PR 1

---

## Фаза 2. Телеметрия обходов (PR 2)

### Task 7: Событие `navigation` и запись

**Files:**
- Create: `crates/ci-core/src/telemetry/navigation.rs`, `src/cli/hook/record.rs`
- Modify: `crates/ci-core/src/telemetry.rs` (`pub mod navigation;`), `src/cli/hook/guard.rs`
- Test: `tests/hook.rs`

**Interfaces:**
- Consumes: `Outcome.accesses`, `ToolEvent`.
- Produces:

```rust
pub enum NavAction { WholeRead, RangedRead, CodeSearch, Navigation, Edit, KnowledgeRead } // snake_case
pub enum NavDecision { None, Hint, Deny }
pub struct NavigationEvent {
    pub schema_version: u32,              // 1
    pub timestamp: String,                // now_rfc3339(), до секунды
    pub project_id_hash: String,
    pub harness: String,                  // "claude-code" | "antigravity"
    pub session: String,                  // short_hash(session + ":" + subagent)
    pub agent_role: String,               // "main" | "subagent" | "unknown"
    pub agent_type: Option<String>,
    pub action: NavAction,
    pub decision: NavDecision,
    pub target: Option<String>,           // short_hash(project_id + ":" + rel_path)
    pub lines: Option<usize>,
    pub covered: bool,
    pub binary_version: String,
}
pub fn short_hash(s: &str) -> String;     // первые 16 hex-символов SHA-256
pub struct NavigationLog { /* <telemetry_dir>/navigation */ }
impl NavigationLog {
    pub fn new(telemetry_dir: &Path) -> Self;
    pub fn append(&self, events: &[NavigationEvent]) -> Result<()>;          // YYYY-MM.jsonl
    pub fn read(&self, month: Option<&str>) -> Result<Vec<NavigationEvent>>; // незнакомые строки пропускает
}
```

- [ ] **Step 1: Падающие тесты** (`tests/hook.rs`, проект с базой):
  - телеметрия выключена → каталога `telemetry/navigation` нет;
  - включена, `Read big.rs` при `deny` → одна строка: `whole_read`, `deny`, `lines: 201`, `covered: true`;
  - файл журнала не содержит `big.rs`, `src/`, `cat `, `sess-a` и корня проекта;
  - `cat a.rs b.rs` → две строки; `Edit` того же файла → тот же `target`;
  - `telemetry/navigation` — обычный файл вместо каталога → ответ `guard` прежний, код 0;
  - `telemetry report` после записей не падает, `read_all_events` их не видит;
  - событие вне проекта с базой не пишется.
- [ ] **Step 2:** `rtk cargo nextest run -E 'test(navigation)'` → FAIL
- [ ] **Step 3: Реализовать.** Для `Search`, `Edit`, `Navigation`, `Other` при выключенной телеметрии выйти до поиска базы. Строку писать одним `write_all` в режиме append.
- [ ] **Step 4:** та же команда → PASS; повторить замер из задачи 5, шаг 7, с включённой телеметрией → p95 ≤ 50 мс
- [ ] **Step 5: Commit** `feat(telemetry): record navigation and bypasses from the guard hook`

### Task 8: Раздел отчёта

**Files:**
- Modify: `crates/ci-core/src/telemetry/navigation.rs`, `src/cli/telemetry.rs`, `crates/ci-core/src/telemetry.rs:803`

**Interfaces:**
- Produces: `pub fn render_navigation_report(events: &[NavigationEvent], full_agent_types: bool) -> String`; флаг `telemetry report --agent-types`.

- [ ] **Step 1: Падающие тесты** на собранных вручную событиях, разрез «агент × роль»:

| События одной сессии по порядку | Ожидание |
|---|---|
| `navigation`, `whole_read` | навигация до содержимого 1/1; полных чтений после навигации 1 |
| `whole_read` deny, `navigation`, `ranged_read` того же файла | навигация до содержимого 1/1; исход отказа — навигация |
| `whole_read` hint, `ranged_read` того же файла | навигация до содержимого 0/1; исход — диапазон того же файла |
| `whole_read` deny; `whole_read` deny, затем `code_search` | исходы — «ничего» и «другое» |
| 5 подряд `ranged_read`/`code_search` без навигации | каскад 1; при 4 событиях — 0; с навигацией раньше — 0 |
| `whole_read` deny файла X, позже `edit` X | оценка ложных отказов 1/1 |

Ещё: `agent_type: "my-agent"` → `custom`, с флагом — полное имя, `Explore` — всегда как есть; события одной секунды сохраняют порядок файла; отчёт печатается, когда есть только `navigation`; `--month` фильтрует и этот раздел.

- [ ] **Step 2:** `rtk cargo nextest run -E 'test(navigation_report) or test(telemetry)'` → FAIL
- [ ] **Step 3: Реализовать.** Исход — следующее событие той же сессии. Встроенные типы, показываемые без флага: `general-purpose`, `Explore`, `Plan`, `claude`, `claude-code-guide`, `statusline-setup`, `self`, `research`. Навигацию подписать «попытки». Строку «Сэкономлено токенов» заменить на «Сэкономлено токенов (верхняя оценка)».
- [ ] **Step 4:** та же команда → PASS; `rtk mise run ship` → зелёный
- [ ] **Step 5: Commit** `feat(telemetry): report navigation and bypasses by agent and role`, PR 2

---

## Фаза 3. CLI, `setup`, тексты (PR 3, сливать после М1)

### Task 9: `subsystems` и `mcp --require-path`

**Files:**
- Create: `src/cli/subsystems.rs`; Modify: `src/cli/mod.rs`, `src/cli/mcp.rs`, `crates/ci-mcp/src/handlers.rs:343`, `crates/ci-mcp/src/server.rs:135,840`
- Test: `tests/cli.rs`, `crates/ci-mcp/src/lib.rs`

**Interfaces:**
- Produces: `context-init subsystems [PATH]`; `context-init mcp [PATH] [--require-path]`; `run_mcp_server(default_root: Option<&Path>, require_path: bool)`; `ContextInitServer::with_require_path(self, bool) -> Self`.

- [ ] **Step 1: Падающие тесты.**
  - `subsystems` → строка на подсистему `<id> (<n> files, <t> tokens): <summary>`; с `--compact` — JSON-массив одной строкой с полями `context_get_subsystems`, без постраничности; без базы — ошибка, как у `search`.
  - Сервер с `require_path`, рабочий каталог — проект с базой: вызов без `path` → `invalid_params` с текстом `pass "path": the absolute path of the project root`; `path: "."` и `path: "src"` → та же ошибка; абсолютный путь → ответ; корень от клиента без `path` → ответ. Без флага поведение прежнее.
  - `mcp /repo --require-path` вместе → ошибка разбора аргументов (`conflicts_with`).
- [ ] **Step 2:** `rtk cargo nextest run --workspace -E 'test(subsystems) or test(require_path)'` → FAIL
- [ ] **Step 3: Реализовать.** Сбор строк подсистем вынести из `get_subsystems` в общую функцию. В режиме `require_path` шаги с `cwd` в `resolve_project_root` не выполняются; поиск по имени репозитория (`child_repo`, `workspace_roots`) остаётся.
- [ ] **Step 4:** та же команда → PASS
- [ ] **Step 5: Commit** `feat(cli): add subsystems command and mcp --require-path`

### Task 10: `setup` ведёт на плагин, `--remove`

**Files:**
- Create: `src/cli/setup/remove.rs`; Modify: `src/cli/setup/{mod,merge,rules}.rs`
- Test: `tests/cli.rs:1251-1346,1750`, тесты в `remove.rs`

**Interfaces:**
- Produces:

```rust
pub struct RemovePlan {
    pub harness: Harness, pub writes: Vec<PlannedWrite>,
    pub deletes: Vec<PathBuf>, pub skipped: Vec<(PathBuf, String)>, // путь и причина
}
pub fn plan_remove(h: Harness, dirs: &HomeDirs) -> Result<RemovePlan>;
pub fn remove_json(existing: &str) -> Result<Option<String>>;   // None — записи не было
pub fn remove_toml(existing: &str) -> Result<Option<String>>;
pub fn remove_marked_block(existing: &str) -> Option<String>;
pub fn is_released_skill(text: &str) -> bool;
```

- [ ] **Step 1: Получить тексты выпущенных скиллов.** Шаблон различается в v0.3.0, v0.4.0, v0.5.0 (тот же до v0.9.0) и v0.10.0. Отрендерить `skill_file` каждой версии из `git show "<tag>:src/cli/setup/…"`, убрать `rtk `, взять первые 8 байт SHA-256 как `u64` (big endian): `const RELEASED_SKILLS: [u64; 4]`, десятичными числами. `is_released_skill` нормализует так же.
- [ ] **Step 2: Падающие тесты.**
  - `setup claude-code` и `setup antigravity`, в том числе с `--write`: печатают команды из дизайна, раздел 4, файлов не создают. `setup all --write` пишет остальных агентов, для этих двух печатает команды. `setup gemini-cli` печатает предупреждение, что `~/.gemini/GEMINI.md` читает и Antigravity.
  - `setup claude-code --remove` без `--write`: дифф, файлы не тронуты. С `--write`: запись `context-init` исчезла, соседние серверы и поля на месте, есть резервная копия, `SKILL.md` выпущенной версии удалён (с `rtk` и без).
  - Изменённый `SKILL.md` остаётся и назван; цель за символической ссылкой (файл или его каталог) остаётся и названа; текст вокруг блока между маркерами не меняется; повторный `--remove --write` ничего не меняет.
  - `antigravity_remove_keeps_block_used_by_gemini_cli`: в `~/.gemini/settings.json` есть `context-init` → блок в `GEMINI.md` остаётся и назван.
- [ ] **Step 3:** `rtk cargo nextest run -E 'test(setup) or test(remove)'` → FAIL
- [ ] **Step 4: Реализовать.** `skill_file` и `RuleTarget::SkillFile` больше никто не пишет: удалить. Образец для теста удаления — `tests/fixtures/setup/skill-v0.9.0.md` (вывод выпущенной версии). Прежние тесты записи для `claude-code` (`cli_setup_write_claude_code`, `setup_writes_subagent_section`, `cli_setup_write_twice_no_second_backup`) перевести на `codex`.
- [ ] **Step 5:** та же команда → PASS
- [ ] **Step 6: Commit** `feat(setup): point to the plugin and add --remove`

### Task 11: Все тексты из таблицы

**Files:**
- Modify: `src/cli/setup/rules.rs`, `crates/ci-mcp/src/server.rs:748-756`, `crates/ci-core/src/analysis/generator.rs:1509-1524`, `AGENTS.md`, `dist-workspace.toml:10-11`
- Delete: `src/cli/setup/rule_template.md`, `.agents/skills/context-init/`

- [ ] **Step 1: Падающие тесты.** Блок `setup` ≤ 25 строк и содержит `cli_line` для `search`, `pack-toc`, `pack-files`, `graph`; `rtk` только при `rtk == true`. `SERVER_INSTRUCTIONS` содержит поля `mcp` таблицы, не содержит `rtk`, ≤ 4096 байт. Секция `AGENTS.md` не содержит `rtk` и одинакова с `rtk` в PATH и без него; на русском, заголовок и ссылка на `context_get_subsystems` прежние.
- [ ] **Step 2:** `rtk cargo nextest run --workspace -E 'test(rule) or test(instructions) or test(agents_md)'` → FAIL
- [ ] **Step 3: Реализовать** сборку в `guidance.rs`: `render_rule(rtk: bool)`, `server_instructions()`, `agents_section(map_pointer: &str)`. Константа `RULE_TEMPLATE` исчезает.
- [ ] **Step 4: Удалить скилл `.agents/skills/context-init/`.** В `AGENTS.md`, вне генерируемой секции, перенести то, чего там нет: служебные каталоги игнорируются на любом уровне пути (`is_ignored_path`); JSON и MD базы заканчиваются `\n`. Ссылки на удалённое: `rtk rg -n 'rule_template|skills/context-init' --glob '!docs/**' --glob '!reports/**'` → только `setup` и плагин.
- [ ] **Step 5: Убрать цели `x86_64-apple-darwin` и `aarch64-apple-darwin`** из `dist-workspace.toml`.
- [ ] **Step 6:** команда шага 2 → PASS; `rtk mise run ship` → зелёный, второй прогон ничего не меняет
- [ ] **Step 7: Commit** `refactor(core): build all agent texts from one table`, PR 3. В описании: секция `AGENTS.md` один раз изменится во всех проектах при следующем `update`.

---

## Фаза 4. Файлы плагина (ветка `feat/plugin`, PR 4 — после релиза бинарника)

Ветка создаётся от ветки фазы 3, до её слияния: на ней идут опыты шага 6. После слияния фаз 1–3 перебазируется на `main`.

### Task 12: Манифесты и обёртка

**Files:**
- Create: `.claude-plugin/plugin.json`, `.claude-plugin/marketplace.json`, `.antigravity-plugin/plugin.json`, `mcp_config.json`, `hooks/hooks.json`, `hooks/run.sh`, `hooks.json`
- Test: `tests/plugin_files.rs`

**Interfaces:**
- Consumes: `hook guard|session-start --harness claude|agy`, код 2 на незнакомое событие, `mcp --require-path`.
- Produces: `hooks/run.sh <event> <claude|agy>`, внутри `MIN_VERSION="X.Y.Z"`.

- [ ] **Step 1: Падающие тесты структуры.** Версии в трёх манифестах равны (начальная `0.1.0`); `marketplace.json`: `name: "context-init"`, `source: "./"`; каждая команда хуков ссылается на существующий файл и событие, которое знает `context-init hook --help`; `guard` у Claude имеет `onFailure: "continue"`; matcher'ы равны дизайну, 5.3; `.mcp.json` в корне нет; аргументы MCP — `["mcp", "${CLAUDE_PROJECT_DIR}"]` и `["mcp", "--require-path"]`.
- [ ] **Step 2: Падающие тесты `run.sh`** (`#[cfg(unix)]`, подставной `context-init` в PATH):

| Бинарник | `guard` | `session-start`, проект с базой | `session-start`, без базы |
|---|---|---|---|
| нет в PATH | пусто, 0 | строка А, 0 | пусто, 0 |
| код 2 | пусто, 0 | строка Б, 0 | пусто, 0 |
| код 1, 101, вывод и затем сбой | пусто, 0 | пусто, 0 | пусто, 0 |
| код 0, печатает JSON | тот же JSON, 0 | пусто, 0 | пусто, 0 |

Строка А: `context-init is not installed. Install it: cargo binstall context-init`. Строка Б: `context-init is too old for this plugin. Update to >= X.Y.Z: cargo binstall context-init`, где `X.Y.Z` — `MIN_VERSION`. Проект — `${CLAUDE_PROJECT_DIR:-$PWD}`.

- [ ] **Step 3:** `rtk cargo nextest run --test plugin_files` → FAIL
- [ ] **Step 4: Реализовать.** POSIX sh, запуск через `sh "<путь>/hooks/run.sh" …`: бит исполнения на Windows не нужен. У Claude путь через `${CLAUDE_PLUGIN_ROOT}`, у Antigravity относительный (`./hooks/run.sh`), рабочий каталог там — корень плагина. Вывод бинарника сначала собрать, печатать только при коде 0. Таймаут хуков 5 с. В `hooks.json` Antigravity только `PreToolUse`.
- [ ] **Step 5:** та же команда → PASS; `rtk shellcheck hooks/run.sh` и `claude plugin validate .` → без ошибок
- [ ] **Step 6: Commit** `feat(plugin): add claude code and antigravity plugin files`
- [ ] **Step 7: Установка из ветки, после «да».** Claude, чистый профиль: `claude plugin marketplace add <путь worktree>`, `claude plugin install context-init@context-init`; в сессии отвечает MCP и срабатывает отказ на чтение базы. Antigravity: пользователь ставит симлинк на worktree и проверяет то же, плюс вызов MCP без `path` → ошибка. Итог дописать в `2026-12-24-plugin-probes.md`.

### Task 13: CI и README

**Files:**
- Modify: `.github/workflows/ci.yml` (job `plugin`), `README.md:18-34`
- Create: `scripts/check-plugin-version.sh`, `scripts/check-plugin-with-release.sh`

- [ ] **Step 1: `check-plugin-version.sh <base-ref>`.** Код 1, если файлы плагина (`.claude-plugin/`, `.antigravity-plugin/`, `hooks/`, `hooks.json`, `mcp_config.json`, `skills/`) изменены относительно базы, а версия не выросла. Проверка в клоне в scratchpad: правка `run.sh` без версии → 1, с версией → 0, правка только `src/` → 0.
- [ ] **Step 2: `check-plugin-with-release.sh`.** Скачивает v0.9.0 и релиз `MIN_VERSION` через `gh release download`. На 0.9.0: `run.sh guard claude` с входом `rm -rf ./x` → пусто, код 0; `telemetry report` при заполненном `telemetry/navigation/` → код 0. На `MIN_VERSION`: релиз существует, `run.sh guard claude` по чтению базы → `deny`.
- [ ] **Step 3: Job `plugin`** на `ubuntu-latest`: оба скрипта, `fetch-depth: 0`, `GH_TOKEN`.
- [ ] **Step 4: README,** раздел «Установка»: команды из дизайна, раздел 4, дословно; обновление плагина; Windows только с Git Bash; удаление прежней установки через `setup <agent> --remove --write`; секция `[hooks.*]` и предупреждение, что старые бинарники её не читают.
- [ ] **Step 5: Commit** `ci(plugin): check plugin version and minimum binary`
- [ ] **Step 6: После релиза бинарника** записать его версию в `MIN_VERSION`, commit `chore(plugin): set the minimum binary version`, `rtk mise run ship` → зелёный. **СТОП:** слияние PR 4 — после «да» пользователя (шаг 7).

### Task 14: Включить то, что прошло опыт

Выполняется после шага 6, до релиза бинарника, отдельным PR. Без результата опыта задачу не начинать.

**Files:**
- Modify: `crates/ci-core/src/config.rs` (значения по умолчанию), `src/cli/hook/mod.rs`, на ветке плагина `hooks/hooks.json`, `skills/context-init/SKILL.md`; Test: `config.rs`, `tests/plugin_files.rs`

- [ ] **Step 1: Перенести итог опыта в тест значений по умолчанию:** Claude — победитель (`deny`, `hint` или `off`); Antigravity — `deny`, если он прошёл у Claude и в ручной пробе, иначе `off`. Не прошло у обоих → СТОП, решает пользователь.
- [ ] **Step 2: `SubagentStart`:** прошёл → событие видимо в `--help` и добавлено в `hooks/hooks.json`; не прошёл → код и текст удалить.
- [ ] **Step 3: Скилл:** прошёл раздел 8 дизайна → `skills/context-init/SKILL.md` и тест, что каждая команда `context-init …` в нём есть в `COMMANDS`; не прошёл → каталога `skills/` нет.
- [ ] **Step 4:** `rtk mise run ship` → зелёный
- [ ] **Step 5: Commit** `feat(hook): enable the guard mode proven by the experiment`
