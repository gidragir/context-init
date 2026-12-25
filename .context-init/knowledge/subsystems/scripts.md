---
directory: scripts
source:
  kind: git
  blob_sha: 7d4ceb137a7215319763650065c9769bd9b85a559c851c0e81459887ea8f0824
  commit_sha: b1dfa3c7ffefe83d51d123a5e523f83efc9027f0
generated_by:
  component: context-init
  role: update
  model: none
freshness:
  total_entries: 14
  sampled_entries: 14
  unsampled_entries: 0
  pending_child_changes: 0
---

# Подсистема: Scripts (L1)

Модуль и компоненты директории `scripts` (14 файлов)

> **Идентификатор:** `scripts`
> **Теги:** Rust (Cargo), scripts

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `scripts/audit-sessions.py` | Исходный код |
| `scripts/probe-adoption.sh` | Исходный код |
| `scripts/probes/01-telemetry-wiring.md` | Исходный код |
| `scripts/probes/02-card-rendering.md` | Исходный код |
| `scripts/probes/03-agent-handoff-flow.md` | Исходный код |
| `scripts/probes/04-default-tokens.md` | Исходный код |
| `scripts/probes/05-search-boost.md` | Исходный код |
| `scripts/probes/06-hook-payloads.md` | Исходный код |
| `scripts/probes/recorder-plugin/hooks.json` | Исходный код |
| `scripts/probes/recorder-plugin/hooks/hooks.json` | Исходный код |
| `scripts/probes/recorder-plugin/mcp_config.json` | Исходный код |
| `scripts/probes/recorder-plugin/record.sh` | Исходный код |
| `scripts/tests/fixtures/claude/proj/main/subagents/agent-1.meta.json` | Исходный код |
| `scripts/tests/test_audit_sessions.py` | Исходный код |

## 🔑 Ключевой контракт и экспорты
```text
def new_counters() -> Dict[str, int]
def read_subagent_type(jsonl_path: Path) -> str
def iter_tool_uses(line: str) -> Iterable[Tuple[str, dict]]
def audit_transcript_file(jsonl_path: Path, counts: Dict[str, int]) -> None
def audit_claude_dir( claude_dir: Path, project_substr: Optional[str] ) -> Dict[str, Dict[str, Dict[str, int]]]
def resolve_antigravity_dirs(arg: Optional[str]) -> List[Path]
def audit_antigravity(dirs: Iterable[Path]) -> Tuple[int, Counter]
def format_json_output( claude_results: Dict[str, Dict[str, Dict[str, int]]], ag_dbs: int, ag_tools: Counter, ) -> str
```

## 🧪 Запуск и тестирование
```bash
rtk mise run test
```
