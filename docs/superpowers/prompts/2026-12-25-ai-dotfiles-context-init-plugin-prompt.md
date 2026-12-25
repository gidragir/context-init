Переведи ai-dotfiles на плагин context-init из репозитория gidragir/context-init (context-init#20). Подключение — такое же, как у superpowers: без копий, обёрток и своих хуков.

Начинай только когда выполнено всё (проверь сам, иначе остановись и скажи, чего не хватает):
- плагин влит в `main` репозитория context-init (есть `.claude-plugin/marketplace.json`);
- выпущен и установлен на хосте `context-init` >= 0.10.0 (`context-init hook guard --help` отвечает).

Сделать одним PR (MCP общий для обоих агентов, поэтому оба переключаются одним коммитом):

1. `agents/vendor/context-init/`: удалить копию, добавить git submodule `https://github.com/gidragir/context-init` по тому же пути. Строки в `links.toml` и `agents/antigravity/config.plugins.json` не меняются.
2. Claude, `agents/claude/settings.env.json`: в `extraKnownMarketplaces` — `context-init` (github, `gidragir/context-init`), в `enabledPlugins` — `context-init@context-init`. Убрать хук `PreToolUse` на `Read`, который зовёт `context-init-hook.sh`. В `TOKEN_OPTIMIZER_*` добавить имена вида `mcp__plugin_context-init_context-init__*`.
3. Удалить `agents/mcp.json` → сервер `context-init` (плагин объявляет свой) и `hooks/context-init-hook.sh`.
4. `agents/skills/manifest.toml`: убрать цель `claude` у `context-init` (и ссылку `~/.claude/skills/context-init`). Цель `hermes`: направить на `skills/context-init` внутри submodule или убрать.
5. `agents/rules/manifest.toml`: убрать вывод, который пишет в `agents/vendor/context-init/rules/` (это теперь submodule). Правило context-init для Antigravity перенести в части его `AGENTS.md` (лимиты 22000 байт, 160 строк). Правило сократить: запреты и подсказки теперь даёт хук плагина.
6. `bin/agent-usage` (строки около 244 и 336) и `bin/ai-status.sh` (около 161): новые имена — Claude `mcp__plugin_context-init_context-init__*`, Antigravity `ServerName = context-init_context-init`. Старые имена в `agent-usage` оставить: по ним читается история.
7. `tests/scripts/test-context-init-plugin.sh` и `check-hygiene.sh`: переписать проверки старой раскладки.

Проверка после `ygg apply`: в `claude plugin list` — `context-init@context-init`, а `context-init@skills-dir` нет; `claude mcp list` — один сервер context-init; в новой сессии Claude и в приложении Antigravity чтение `.context-init/knowledge/L0_index.md` получает отказ, а `git status` в терминале ведёт себя как раньше. Antigravity CLI (`agy`) не запускать.

Конфиг: секции `[hooks.*]` в `~/.config/context-init/config.toml` добавлять только после того, как на хосте не останется бинарников старше 0.10.0.
