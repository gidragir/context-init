---
name: context-init
description: Use in a repository that has .context-init/knowledge/ when looking for where something is implemented, before reading a source file longer than 200 lines, or when handing a code task to a subagent.
---

# Navigating with context-init

The repository is indexed by subsystem. Ask the index first, then read only the lines you need.

1. Find the subsystem: `context-init search "<query>"` (MCP: `context_search`). The whole map: `context-init subsystems` (MCP: `context_get_subsystems`).
2. Outline it with line numbers: `context-init pack <subsystem_id> --toc` (MCP: `context_pack` with `mode: "toc"`).
3. Read the lines you need with your file tool, or take exact files: `context-init pack <subsystem_id> --files <file> --no-compress`.

Over MCP always pass `"path": "<repo_root>"`. A reply ending in `truncated: true` continues with `cursor`.

## Handing work to a subagent

A subagent does not see this skill. Put into its prompt, with the real subsystem id and, when it starts elsewhere, the project root:

`context-init pack <subsystem_id> --toc --files <file>`

## Callers and drift

- Who calls a Rust function, and what a change can reach: `context-init graph <name>`.
- After adding, moving or removing files: `context-init check --compact`.

## When not to use it

- A file of 200 lines or fewer: read it.
- A known exact string: your search tool is faster.
- No `.context-init/knowledge/` in the repository: work as usual.
- The index does not list a file: `search` for a symbol from it, do not read neighbours one by one.

Never open files under `.context-init/knowledge/` directly: the commands above return the same content within a token budget.
