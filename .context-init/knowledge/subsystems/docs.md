---
directory: docs/adr
source:
  kind: git
  blob_sha: 7a7b802e80baf7dc62a46192fdc488a4ed4620c0c98c7e9aaea794996620b450
  commit_sha: 485fdc39d834a37ef32cac3b457457912bfbde5b
generated_by:
  component: context-init
  role: llm
  model: local
freshness:
  total_entries: 2
  sampled_entries: 2
  unsampled_entries: 0
  pending_child_changes: 0
---

# Подсистема: Docs (L1)

Архитектурные решения (ADR) проекта context-init.

> **Идентификатор:** `docs`
> **Теги:** Rust (Cargo), docs

## 📁 Точки входа и структура файлов

| Файл | Статус |
| :--- | :--- |
| `docs/adr/0001-working-tree-content-hash-for-card-freshness.md` | Исходный код |
| `docs/adr/0002-content-defined-card-freshness.md` | Исходный код |

## 🧪 Запуск и тестирование
```bash
rtk mise run test
```
