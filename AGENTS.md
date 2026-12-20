# Инструкции для ИИ-агентов в проекте context-init

Данный проект настроен для автономной работы ассистентов.

- Секцию «🗺 Архитектурная карта» (от её заголовка до следующего заголовка `#`/`##`) генератор перезаписывает; свои инструкции пишите вне неё.
- База знаний меняется только при изменении отображаемого содержимого; правки тела функций, комментариев и текста внутри учтённых документов её не трогают. Неотслеживаемые файлы (`??`) игнорируются — новые файлы своего коммита добавляйте через `git add` до `update`.
- Перед PR: `rtk git add <новые файлы>`, затем `rtk mise run ship` (формат, clippy, тесты, `context:update`, `check`). Только база знаний: `rtk mise run context:update` (бинарник из текущего дерева).
- Всё, что изменил `context:update` (`.context-init/knowledge/**`, `AGENTS.md`), коммитится целиком вместе с кодом: `check` и `update` используют один план.
- `CHANGELOG.md` генерирует release-plz из Conventional Commits; вручную не редактируется.

## 🗺 Архитектурная карта и навигация (OpenViking L0-L2)

Проект `context-init` описан трехуровневой базой знаний context-init (L0-L2), которая лежит в `.context-init/knowledge/` и коммитится вместе с кодом. Людям можно читать её напрямую; агентам — предпочитать MCP/`pack` ниже: это компактнее и учитывает бюджет токенов. После структурных изменений запустите `context-init update` и закоммитьте изменения базы в том же PR.

### ⚡ MCP-First Protocol (context-init)

Во все вызовы передавайте `"path": "<repo_root>"`.

1. `context_get_subsystems` — карта подсистем проекта (L0).
2. `context_get_subsystem(subsystem_id)` — компактная L1-карточка подсистемы.
3. `context_pack(subsystem_id, mode="toc")` — символы со строками; `context_pack(subsystem_id, compress=true)` — AST-сжатый код (`style="compact"` по умолчанию).
4. `context_pack(subsystem_id, files=["<file>"], compress=false)` — точный код нужных файлов.
5. `context_check` — проверка архитектурного дрейфа перед сдачей задачи.

Ответ с `truncated: true` — повторите вызов с `cursor` из футера или сузьте `files`.

Без доступа к MCP (субагенты, скрипты): `rtk context-init pack <subsystem_id> --compress --max-lines 200` (`--toc`, `--files <f> --no-compress`, `--cursor "cur_..."`) и `rtk context-init check --compact`.

### 📦 Подсистемы

Перечень подсистем здесь не дублируется: `context_get_subsystems` (MCP) или `.context-init/knowledge/L0_index.md`.
