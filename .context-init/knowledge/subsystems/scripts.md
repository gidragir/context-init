---
directory: scripts
source:
  kind: git
  blob_sha: 5ad4d7fdef241b6a3291fddef84d06aed883ade2edee8310f05719e5e02d1634
  commit_sha: a3d6e99aa6bc879bddd20071d30750b3886aedf5
generated_by:
  component: context-init
  role: update
  model: none
freshness:
  total_entries: 10
  sampled_entries: 10
  unsampled_entries: 0
  pending_child_changes: 0
---

# Подсистема: Scripts (L1)

Модуль и компоненты директории `scripts` (10 файлов)

> **Идентификатор:** `scripts`
> **Теги:** Rust (Cargo), scripts

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `scripts/audit-sessions.py` | Исходный код |
| `scripts/check-plugin-version.sh` | Исходный код |
| `scripts/probe-adoption.sh` | Исходный код |
| `scripts/probes/01-telemetry-wiring.md` | Исходный код |
| `scripts/probes/02-card-rendering.md` | Исходный код |
| `scripts/probes/03-agent-handoff-flow.md` | Исходный код |
| `scripts/probes/04-default-tokens.md` | Исходный код |
| `scripts/probes/05-search-boost.md` | Исходный код |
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
