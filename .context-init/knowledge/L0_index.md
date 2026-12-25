# 🗺 Карта архитектуры: context-init (L0)

> **Стек:** Rust (Cargo) | **Обновлено:** 2026-12-25
> **Описание:** CLI-утилита на Rust для автоматической инициализации и поддержания трехуровневой базы знаний (**OpenViking L0-L2**) для автономных ИИ-ассистентов (Antigravity, Hermes, Claude Code, Cursor, Aider).

## 🚪 Точки входа (Root Entrypoints)
- `src/main.rs`
- `Cargo.toml`
- `mise.toml`

## ⚡️ Быстрые команды
```bash
# Сборка
rtk mise run build

# Тесты
rtk mise run test

# Линтер
rtk mise run lint

# Запуск
rtk cargo run

```

## 🧩 Каталог подсистем (L1)

| Подсистема | Роль / Назначение | Точки входа | L1 Карточка |
| :--- | :--- | :--- | :--- |
| **Ci Core** | Подсистема `crates/ci-core` с ключевыми точками входа: crates/ci-core/Cargo.toml, crates/ci-core/src/lib.rs | `crates/ci-core/Cargo.toml, crates/ci-core/src/lib.rs` | [subsystems/crates_ci-core.md](subsystems/crates_ci-core.md) |
| **Ci Core Analysis** | Модуль анализа для утилиты context-init, который включает в себя функции для определения типа файла, построения детерминированного анализа проекта и предварительной загрузки токенов BPE. | `crates/ci-core/src/analysis/mod.rs` | [subsystems/crates_ci-core_analysis.md](subsystems/crates_ci-core_analysis.md) |
| **Ci Core Analysis Cache** | Модуль-файл `crates/ci-core/src/analysis/cache.rs` | `-` | [subsystems/crates_ci-core_analysis_cache.md](subsystems/crates_ci-core_analysis_cache.md) |
| **Ci Core Analysis Detector** | Модуль и компоненты директории `crates/ci-core/src/analysis/detector` (2 файлов) | `-` | [subsystems/crates_ci-core_analysis_detector.md](subsystems/crates_ci-core_analysis_detector.md) |
| **Ci Core Analysis Detector Gradle** | Модуль-файл `crates/ci-core/src/analysis/detector/gradle.rs` | `-` | [subsystems/crates_ci-core_analysis_detector_gradle.md](subsystems/crates_ci-core_analysis_detector_gradle.md) |
| **Ci Core Analysis Detector Tests** | Тесты для детектора анализа в модуле ci-core. | `-` | [subsystems/crates_ci-core_analysis_detector_tests.md](subsystems/crates_ci-core_analysis_detector_tests.md) |
| **Ci Core Analysis Detector Tests Classifier** | Модуль-файл `crates/ci-core/src/analysis/detector/tests_classifier.rs` | `-` | [subsystems/crates_ci-core_analysis_detector_tests_classifier.md](subsystems/crates_ci-core_analysis_detector_tests_classifier.md) |
| **Ci Core Analysis Generator** | Модуль-файл `crates/ci-core/src/analysis/generator.rs` | `-` | [subsystems/crates_ci-core_analysis_generator.md](subsystems/crates_ci-core_analysis_generator.md) |
| **Ci Core Analysis Graph** | Граф вызовов Rust: модель, сборка по всем файлам, обход вызывающих и вызываемых, текст ответа команды `graph`. | `-` | [subsystems/crates_ci-core_analysis_graph.md](subsystems/crates_ci-core_analysis_graph.md) |
| **Ci Core Analysis Graph Resolve** | Сопоставляет ссылки с объявлениями и задаёт уверенность ребра. Сомнительный вызов становится неоднозначным и считается скрытым. | `-` | [subsystems/crates_ci-core_analysis_graph_resolve.md](subsystems/crates_ci-core_analysis_graph_resolve.md) |
| **Ci Core Analysis Graph Tests** | Тесты графа вызовов: уровни уверенности, неоднозначные имена, трейты, циклы, линейность. | `-` | [subsystems/crates_ci-core_analysis_graph_tests.md](subsystems/crates_ci-core_analysis_graph_tests.md) |
| **Ci Core Analysis Lang** | Языковые адаптеры ci-core: символы, публичные сигнатуры и сжатие кода для Rust, Python, BSL и языков со скобками; разбор метаданных `.mdo`. | `crates/ci-core/src/analysis/lang/mod.rs` | [subsystems/crates_ci-core_analysis_lang.md](subsystems/crates_ci-core_analysis_lang.md) |
| **Ci Core Analysis Lang Brace** | Адаптер языков со скобочным синтаксисом: TypeScript, JavaScript, Java, C#, Go. | `-` | [subsystems/crates_ci-core_analysis_lang_brace.md](subsystems/crates_ci-core_analysis_lang_brace.md) |
| **Ci Core Analysis Lang Kotlin** | Модуль-файл `crates/ci-core/src/analysis/lang/kotlin.rs` | `-` | [subsystems/crates_ci-core_analysis_lang_kotlin.md](subsystems/crates_ci-core_analysis_lang_kotlin.md) |
| **Ci Core Analysis Lang Members** | Сканер объявлений, которые адаптеры не отдают отдельными символами: полей, членов интерфейсов, вариантов перечислений, констант, переменных и реэкспортов. Его читают поиск и отпечаток для `check`; `pack --toc` не читает. | `-` | [subsystems/crates_ci-core_analysis_lang_members.md](subsystems/crates_ci-core_analysis_lang_members.md) |
| **Ci Core Analysis Lang Rust** | Модуль-файл `crates/ci-core/src/analysis/lang/rust.rs` | `-` | [subsystems/crates_ci-core_analysis_lang_rust.md](subsystems/crates_ci-core_analysis_lang_rust.md) |
| **Ci Core Analysis Lang Rust Refs** | Извлекает из файла Rust импорты, вызовы и типы получателей для графа. Работает по лексемам, без разбора синтаксиса. | `-` | [subsystems/crates_ci-core_analysis_lang_rust_refs.md](subsystems/crates_ci-core_analysis_lang_rust_refs.md) |
| **Ci Core Analysis Lang Text** | Модуль-файл `crates/ci-core/src/analysis/lang/text.rs` | `-` | [subsystems/crates_ci-core_analysis_lang_text.md](subsystems/crates_ci-core_analysis_lang_text.md) |
| **Ci Core Analysis Pack** | Модуль-файл `crates/ci-core/src/analysis/pack.rs` | `-` | [subsystems/crates_ci-core_analysis_pack.md](subsystems/crates_ci-core_analysis_pack.md) |
| **Ci Core Analysis Recover** | Модуль восстановления для утилиты context-init, который предоставляет функции для обнаружения и анализа конфликтов в базе знаний. | `-` | [subsystems/crates_ci-core_analysis_recover.md](subsystems/crates_ci-core_analysis_recover.md) |
| **Ci Core Analysis Scan** | Модуль-файл `crates/ci-core/src/analysis/scan.rs` | `-` | [subsystems/crates_ci-core_analysis_scan.md](subsystems/crates_ci-core_analysis_scan.md) |
| **Ci Core Analysis Scope** | Модуль определения области анализа проекта, который игнорирует определенные директории и файлы, чтобы улучшить точность анализа. | `-` | [subsystems/crates_ci-core_analysis_scope.md](subsystems/crates_ci-core_analysis_scope.md) |
| **Ci Core Analysis Task** | Модуль для построения дайджеста задачи, используя данные проекта, Git-загрузчик и индекс L0. Включает в себя структуру запроса для сбора информации о задаче. | `-` | [subsystems/crates_ci-core_analysis_task.md](subsystems/crates_ci-core_analysis_task.md) |
| **Ci Core Config** | Модуль-файл `crates/ci-core/src/config.rs` | `-` | [subsystems/crates_ci-core_config.md](subsystems/crates_ci-core_config.md) |
| **Ci Core Git** | Модуль-файл `crates/ci-core/src/git.rs` | `-` | [subsystems/crates_ci-core_git.md](subsystems/crates_ci-core_git.md) |
| **Ci Core Guidance** | Модуль-файл `crates/ci-core/src/guidance.rs` | `-` | [subsystems/crates_ci-core_guidance.md](subsystems/crates_ci-core_guidance.md) |
| **Ci Core Openviking** | Модуль-файл `crates/ci-core/src/openviking.rs` | `-` | [subsystems/crates_ci-core_openviking.md](subsystems/crates_ci-core_openviking.md) |
| **Ci Core Search** | Модуль-файл `crates/ci-core/src/search.rs` | `-` | [subsystems/crates_ci-core_search.md](subsystems/crates_ci-core_search.md) |
| **Ci Core Storage** | Модуль-файл `crates/ci-core/src/storage.rs` | `-` | [subsystems/crates_ci-core_storage.md](subsystems/crates_ci-core_storage.md) |
| **Ci Core Telemetry** | Модуль и компоненты директории `crates/ci-core/src/telemetry` (2 файлов) | `-` | [subsystems/crates_ci-core_telemetry.md](subsystems/crates_ci-core_telemetry.md) |
| **Ci Core Telemetry Navigation** | Модуль-файл `crates/ci-core/src/telemetry/navigation.rs` | `-` | [subsystems/crates_ci-core_telemetry_navigation.md](subsystems/crates_ci-core_telemetry_navigation.md) |
| **Ci Llm** | Подсистема `crates/ci-llm` с ключевыми точками входа: crates/ci-llm/Cargo.toml, crates/ci-llm/src/lib.rs | `crates/ci-llm/Cargo.toml, crates/ci-llm/src/lib.rs` | [subsystems/crates_ci-llm.md](subsystems/crates_ci-llm.md) |
| **Ci Llm Decorators** | Модуль-файл `crates/ci-llm/src/decorators.rs` | `-` | [subsystems/crates_ci-llm_decorators.md](subsystems/crates_ci-llm_decorators.md) |
| **Ci Llm Enrich** | Модуль-файл `crates/ci-llm/src/enrich.rs` | `-` | [subsystems/crates_ci-llm_enrich.md](subsystems/crates_ci-llm_enrich.md) |
| **Ci Llm Prompts** | Модуль-файл `crates/ci-llm/src/prompts.rs` | `-` | [subsystems/crates_ci-llm_prompts.md](subsystems/crates_ci-llm_prompts.md) |
| **Ci Llm Providers** | Модуль-файл `crates/ci-llm/src/providers.rs` | `-` | [subsystems/crates_ci-llm_providers.md](subsystems/crates_ci-llm_providers.md) |
| **Ci Llm Router** | Модуль-файл `crates/ci-llm/src/router.rs` | `-` | [subsystems/crates_ci-llm_router.md](subsystems/crates_ci-llm_router.md) |
| **Ci Llm Schema** | Модуль-файл `crates/ci-llm/src/schema.rs` | `-` | [subsystems/crates_ci-llm_schema.md](subsystems/crates_ci-llm_schema.md) |
| **Ci Mcp** | Подсистема `crates/ci-mcp` с ключевыми точками входа: crates/ci-mcp/Cargo.toml, crates/ci-mcp/src/lib.rs | `crates/ci-mcp/Cargo.toml, crates/ci-mcp/src/lib.rs` | [subsystems/crates_ci-mcp.md](subsystems/crates_ci-mcp.md) |
| **Ci Mcp Handlers** | Модуль-файл `crates/ci-mcp/src/handlers.rs` | `-` | [subsystems/crates_ci-mcp_handlers.md](subsystems/crates_ci-mcp_handlers.md) |
| **Ci Mcp Pagination** | Модуль-файл `crates/ci-mcp/src/pagination.rs` | `-` | [subsystems/crates_ci-mcp_pagination.md](subsystems/crates_ci-mcp_pagination.md) |
| **Ci Mcp Pipeline** | Модуль-файл `crates/ci-mcp/src/pipeline.rs` | `-` | [subsystems/crates_ci-mcp_pipeline.md](subsystems/crates_ci-mcp_pipeline.md) |
| **Ci Mcp Server** | Модуль-файл `crates/ci-mcp/src/server.rs` | `-` | [subsystems/crates_ci-mcp_server.md](subsystems/crates_ci-mcp_server.md) |
| **Ci Mcp Tools** | Модуль-файл `crates/ci-mcp/src/tools.rs` | `-` | [subsystems/crates_ci-mcp_tools.md](subsystems/crates_ci-mcp_tools.md) |
| **Docs** | Документация и планы для проекта context-init, включая дизайн и стратегии внедрения. | `-` | [subsystems/docs.md](subsystems/docs.md) |
| **Hooks** | Модуль и компоненты директории `hooks` (2 файлов) | `-` | [subsystems/hooks.md](subsystems/hooks.md) |
| **References** | Модуль и компоненты директории `references` (1 файлов) | `-` | [subsystems/references.md](subsystems/references.md) |
| **Reports** | Отчеты и документы для проекта context-init, включая результаты исследований и анализ. | `-` | [subsystems/reports.md](subsystems/reports.md) |
| **Scripts** | Модуль и компоненты директории `scripts` (10 файлов) | `-` | [subsystems/scripts.md](subsystems/scripts.md) |
| **Skills** | Модуль и компоненты директории `skills` (1 файлов) | `-` | [subsystems/skills.md](subsystems/skills.md) |
| **Исходный код** | Исходный код CLI-утилиты на Rust для автоматической инициализации и поддержания трехуровневой базы знаний OpenViking L0-L2 для автономных ИИ-ассистентов. | `src/main.rs` | [subsystems/src.md](subsystems/src.md) |
| **Cli** | Подсистема `src/cli` с ключевыми точками входа: src/cli/mod.rs | `src/cli/mod.rs` | [subsystems/src_cli.md](subsystems/src_cli.md) |
| **Cli Hook** | Подсистема `src/cli/hook` с ключевыми точками входа: src/cli/hook/mod.rs | `src/cli/hook/mod.rs` | [subsystems/src_cli_hook.md](subsystems/src_cli_hook.md) |
| **Cli Hook Shell** | Модуль-файл `src/cli/hook/shell.rs` | `-` | [subsystems/src_cli_hook_shell.md](subsystems/src_cli_hook_shell.md) |
| **Cli Pack** | Модуль-файл `src/cli/pack.rs` | `-` | [subsystems/src_cli_pack.md](subsystems/src_cli_pack.md) |
| **Cli Setup** | Подсистема `src/cli/setup` с ключевыми точками входа: src/cli/setup/mod.rs | `src/cli/setup/mod.rs` | [subsystems/src_cli_setup.md](subsystems/src_cli_setup.md) |
| **Тесты** | Модуль тестирования для CLI-утилиты на Rust, включающий файлы tests/cli.rs, tests/kb_stability.rs и tests/regression_benchmark.rs. Эти тесты обеспечивают проверку функциональности и стабильности утилиты. | `-` | [subsystems/tests.md](subsystems/tests.md) |
| **Tests Fixtures** | Тесты для `tests` | `-` | [subsystems/tests_fixtures.md](subsystems/tests_fixtures.md) |
| **Tests Support** | Тесты для `tests` | `tests/support/mod.rs` | [subsystems/tests_support.md](subsystems/tests_support.md) |

## 📋 Инварианты и правила проекта
- Все внешние крейты и зависимости строго объявляются в Cargo.toml.
- Код должен проходить `rtk cargo clippy --all-targets` и `rtk cargo fmt --check` без ошибок.
- Использование `unsafe` запрещено без исчерпывающего комментария безопасности `// SAFETY:`.
- Публичные структуры и функции должны сопровождаться docstring (`///`).
