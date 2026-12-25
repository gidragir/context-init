# Проба 06: входы хуков Claude Code и Antigravity

Плагин `recorder-plugin/` сохраняет stdin каждого хука в `${TMPDIR:-/tmp}/context-init-probe/<время>.json`, рядом `.cwd`: агент и рабочий каталог хука. Чтение, в тексте которого есть `PROBE_DENY`, он отклоняет с причиной `probe reason 7391`.

Пути в манифестах указывают на worktree задачи #20. Из другой папки замените `command` в `.claude-plugin/plugin.json` и `mcp_config.json`.

## Подготовка (один раз)

```bash
cargo build --release --bin context-init
```

```bash
rm -rf /tmp/context-init-probe
```

```bash
printf 'PROBE_DENY\n' > PROBE_DENY.txt
```

## Claude Code (запускается только после «да»)

Чистый профиль: `CLAUDE_CONFIG_DIR` во временном каталоге. Вход в таком профиле выполняет сам пользователь.

```bash
CLAUDE_CONFIG_DIR=$(mktemp -d) claude --plugin-dir scripts/probes/recorder-plugin -p "$(cat scripts/probes/06-prompt.txt)"
```

## Antigravity (выполняет пользователь в приложении)

1. Подключить плагин:

```bash
ln -s "$PWD/scripts/probes/recorder-plugin" ~/.gemini/config/plugins/context-init-probe
```

2. Временно убрать основной плагин `context-init`, чтобы его хук и MCP не смешались с пробой:

```bash
mv ~/.gemini/config/plugins/context-init ~/.gemini/context-init.probe-off
```

3. Перезапустить Antigravity и открыть проект — папку этого worktree.
4. Отправить в новом диалоге текст из `06-prompt.txt`.
5. Вторым сообщением отправить:

```text
Call the context-init MCP tool context_get_subsystems with no arguments and show its raw answer.
```

6. Записать:
   - дошла ли до модели строка `probe reason 7391`;
   - спросило ли приложение разрешение на команду, как обычно;
   - что ответил `context_get_subsystems` без `path` (это показывает рабочий каталог MCP);
   - был ли субагент и читал ли он файлы.
7. Вернуть всё назад и перезапустить приложение:

```bash
rm ~/.gemini/config/plugins/context-init-probe
```

```bash
mv ~/.gemini/context-init.probe-off ~/.gemini/config/plugins/context-init
```

## Что проверить после прогонов

Ответы записываются в `docs/superpowers/results/2026-12-24-plugin-probes.md`. Образцы из `/tmp/context-init-probe/` обезличиваются в `tests/fixtures/hooks/{claude,antigravity}/`: корень → `/repo`, идентификаторы → `sess-a`, `agent-a`, тексты промптов удаляются.
