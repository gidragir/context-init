# context-init: Нативный SymbolGraph, `context_graph` и общий кэш для git worktree (волна P0)

**Дата:** 2026-11-29  
**Статус:** Черновик на утверждение (P0 волна по итогам ревью `codegraph` vs `context-init`)  
**Context packed:** `crates_ci-core`, `crates_ci-core_analysis`, `crates_ci-core_analysis_cache`, `crates_ci-core_analysis_lang`, `crates_ci-core_git`, `crates_ci-core_storage`, `crates_ci-mcp_tools`, `crates_ci-mcp_handlers`, `src_cli`

---

## 1. Назначение и мотивация (Intent & Why)

`context-init` покрывает макро-архитектурный уровень (OpenViking L0–L2, семантические L1-карточки, нативные детекторы `Rust`/`Gradle`/`1C MDO`/`BSL`/конфигов, CI-гейт дрейфа `check`), но полностью слеп на микро-уровне межфайловых связей символов (`callers`, `callees`, `impact`). При рефакторингах и трассировке вызовов ИИ-агенты вынуждены откатываться к каскадам `rg`/`sg` и повторному чтению файлов.

По итогам сравнительного аудита с `colbymchenry/codegraph` выбран **Вариант 4**: нативный перенос киллер-фич (`SymbolGraph`, `context_graph`, общий кэш для `git worktree`) в Rust-ядро `ci-core`/`ci-mcp`/`src/cli` без втягивания Node.js, `better-sqlite3`, внешнего FS-вотчера и раздувания числа MCP-инструментов.

---

## 2. Цели, не-цели и ограничения

### 2.1. Цели и критерии приёмки (Goals)

| ID | Цель | Критерий приёмки |
| :---: | :--- | :--- |
| **G1** | **Pure-Rust экстракторы ссылок и импортов:** расширение существующих языковых адаптеров (`crates/ci-core/src/analysis/lang/{mod,rust,brace,kotlin,python,bsl}.rs`) без добавления C/C++ зависимостей в `crates/ci-core/Cargo.toml`. | `ci-core` остаётся 100% pure-Rust; `extract_references` извлекает `RawImport`, `UnresolvedRef` и привязки к `SymbolNode` за один проход по файлу. |
| **G2** | **Двухфазный детерминированный `SymbolGraph` (`crates/ci-core/src/analysis/graph.rs`):** граф с 4 типами рёбер (`Calls`, `Imports`, `Implements`, `References`) и 5 уровнями `confidence` (`SameFile = 0.98`, `ExplicitImport = 0.92`, `SameSubsystem = 0.75`, `UniqueGlobal = 0.65`, `Ambiguous = 0.40` + флаг `ambiguous: true`). | Корректное разрешение цепочки `same-file → explicit-import → same-subsystem → unique-global → ambiguous`; явная маркировка коллизий Rust traits (`new`, `run`, `build`) флагом `ambiguous: true`. |
| **G3** | **Общий дисковый кэш `graph_v1.json` для `git worktree`:** хранение в `StoragePaths::cache_dir/<common_repo_hash>/` с ключом от `resolve_common_git_dir(resolve_git_dir(root))` (`crates/ci-core/src/git.rs`) и локальным worktree-оверлеем по `(len, modified_nanos)` / `sha256_hex` (по модели `DiskMetricsCache` из `crates/ci-core/src/analysis/cache.rs`). | Холодная сборка графа на `context-init` `< 150 мс`, тёплый запрос в новом `git worktree` `< 30 мс`; ноль новых файлов в рабочем дереве (`git status` чистый). |
| **G4** | **Единый MCP-инструмент `context_graph` и CLI `context-init graph`:** режимы `callers`, `callees`, `impact` в `crates/ci-mcp/src/tools.rs`, `handlers.rs`, `server.rs` и `src/cli/graph.rs` с фильтрами `file`, `depth` (по умолчанию `2`, clamp `1..=5`), `min_confidence` (по умолчанию `0.60`), пагинацией `paginate_content` (`CursorData.query_hash`, `format_footer`) и телеметрией. | Выдача компактного отчёта с `file:line`, `confidence`, маркером `[ambiguous]` и футером пагинации; все MCP- и CLI-тесты зелёные. |
| **G5** | **Агрегация межподсистемных рёбер (`subsystem_edges()`):** вычисление направленных связей между `SubsystemInfo` как строительного блока для L1-карточек и волны P1 (`context_explore`). | Детерминированная группировка рёбер по парам `(from_subsystem, to_subsystem)` с фильтрацией по `min_confidence`. |

### 2.2. Вне скоупа и отклонённые решения (Non-Goals & Rejected)

1. **Отклонено: подключение `rusqlite`, `tree-sitter` (C-биндинги) или `better-sqlite3`.**  
   Утяжеляет сборку, ломает pure-Rust профиль `crates/ci-core/Cargo.toml` и переносимость единого бинарника.
2. **Отклонено: фоновый FS-демон `watch` / `chokidar`.**  
   Ленивая инкрементальная валидация по `(len, modified_nanos, sha256_hex)` и `ScopeFilter` укладывается в `< 30 мс` без фоновых процессов.
3. **Отклонено: дробление на 5 отдельных MCP-инструментов (`codegraph_callers`, `codegraph_callees`, `codegraph_impact`, `codegraph_dead_code`, `codegraph_files`).**  
   Раздувает схемы в контексте агента; `files` и `symbols` уже покрыты `context_pack`, а трассировка объединяется в один `context_graph(mode)`.
4. **Отложено в волну P1 / P2:**
   - **P1:** одношаговый сборщик `context_explore(task)` и генерация `PreToolUse` hook в `src/cli/setup/`.
   - **P2:** вынос эфемерных Git-курсоров (`commit_sha`) из версионируемых Markdown L1-карточек.
5. **Отклонено: изменение `CURRENT_L0_SCHEMA_VERSION = 4` и структуры `L0_index.json`.**  
   Инвариант `l0_omits_volatile_fields` остаётся без изменений; данные графа не попадают в `L0_index.json`.

### 2.3. Ограничения и инварианты (Constraints)

1. **Изоляция рабочего дерева:** файлы кэша графа никогда не создаются внутри репозитория (исключительно `StoragePaths::cache_dir/<common_repo_hash>/graph_v1.json`). Запись — строго атомарная (`temp` + `rename`) для безопасности параллельных `git worktree`.
2. **Детерминизм:** все коллекции в графе и сериализации используют `BTreeMap` / `BTreeSet` и стабильную сортировку.
3. **Безопасность и границы сканирования:** обход файлов ограничен `ScopeFilter`; проверка `file`-фильтра в запросе `context_graph` отклоняет path traversal (`..`, NUL, симлинки вне корня).

---

## 3. Архитектурные решения и компромиссы (Approaches)

| Вопрос проектирования | Отклонённый вариант | Выбранное решение | Обоснование |
| :--- | :--- | :--- | :--- |
| **Парсер ссылок и вызовов** | Внешний `tree-sitter` C-рантайм / LSP | Расширение существующих pure-Rust адаптеров (`LanguageAdapter::extract_references`) | Нулевой оверхед на сборку, один проход по файлу вместе с `extract_symbol_spans` и нативная поддержка 1С BSL. |
| **Форма MCP API** | 4–5 отдельных инструментов под каждый тип обхода | Один инструмент `context_graph` с параметром `mode: callers \| callees \| impact` | Минимум токенов на MCP tool schemas (`+1` инструмент вместо `+5`), единая пагинация и телеметрия. |
| **Ключ и модель кэша** | Per-worktree кэш (по пути рабочего дерева) | Ключ `common_repo_hash` через `resolve_common_git_dir` + локальный worktree-оверлей | Параллельные субагенты в `git worktree` мгновенно переиспользуют базовый граф без холодной переиндексации. |
| **Точность резолва без компилятора** | Бинарное связывание без оценки достоверности | Явная модель `ResolutionTier` (`confidence: f32`) + флаг `ambiguous: bool` + фильтр `min_confidence` | Исключает ложную уверенность на полиморфных вызовах (Rust traits `new`/`run`/`build`) и позволяет отсекать шум. |

---

## 4. Детальное проектирование

### 4.1. Модель данных `SymbolGraph` (`crates/ci-core/src/analysis/graph.rs`)

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EdgeKind {
    Calls,
    Imports,
    Implements,
    References,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ResolutionTier {
    SameFile,       // 0.98
    ExplicitImport, // 0.92
    SameSubsystem,  // 0.75
    UniqueGlobal,   // 0.65
    Ambiguous,      // 0.40
}

impl ResolutionTier {
    pub fn confidence(self) -> f32 {
        match self {
            Self::SameFile => 0.98,
            Self::ExplicitImport => 0.92,
            Self::SameSubsystem => 0.75,
            Self::UniqueGlobal => 0.65,
            Self::Ambiguous => 0.40,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SymbolNode {
    pub id: String,           // "<rel_path>::<qual_name>@<line_start>"
    pub name: String,         // короткое имя символа
    pub qual_name: String,    // квалифицированное имя (модуль/тип::метод)
    pub kind: String,         // "fn", "struct", "trait", "impl", "method", "procedure", ...
    pub file: String,         // нормализованный относительный путь
    pub subsystem_id: String, // ID подсистемы из L0 или ""
    pub line_start: usize,
    pub line_end: usize,
    pub is_public: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RawImport {
    pub path: String,         // "crate::git::GitBackend", "./utils", "ОбщегоНазначения"
    pub symbol: Option<String>,
    pub alias: Option<String>,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct UnresolvedRef {
    pub from_symbol_id: String,
    pub target_name: String,
    pub qualifier: Option<String>,
    pub kind: EdgeKind,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphEdge {
    pub from: String,         // SymbolNode.id
    pub to: String,           // SymbolNode.id
    pub kind: EdgeKind,
    pub line: usize,
    pub tier: ResolutionTier,
    pub confidence: f32,
    pub ambiguous: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileGraphData {
    pub rel_path: String,
    pub len: u64,
    pub modified_nanos: u64,
    pub sha256_hex: String,
    pub nodes: Vec<SymbolNode>,
    pub imports: Vec<RawImport>,
    pub unresolved: Vec<UnresolvedRef>,
}
```

#### Двухфазный резолвер и запросы

```rust
pub struct SymbolGraph {
    pub nodes: BTreeMap<String, SymbolNode>,
    pub by_name: BTreeMap<String, Vec<String>>,
    pub forward: BTreeMap<String, Vec<GraphEdge>>, // from -> edges
    pub reverse: BTreeMap<String, Vec<GraphEdge>>, // to -> edges
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GraphQueryMode {
    Callers,
    Callees,
    Impact,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImpactGroup {
    pub subsystem_id: String,
    pub files: BTreeMap<String, Vec<GraphEdge>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphQueryResult {
    pub symbol: String,
    pub mode: GraphQueryMode,
    pub depth: usize,
    pub min_confidence: f32,
    pub matched_nodes: Vec<SymbolNode>,
    pub edges: Vec<GraphEdge>,
    pub impact_by_subsystem: Vec<ImpactGroup>,
}
```

- **Фаза 1 (сбор):** по списку файлов из `ScopeFilter` каждый файл парсится один раз; извлекаются `SymbolNode`, `RawImport`, `UnresolvedRef`.
- **Фаза 2 (резолв):** для каждого `UnresolvedRef` кандидаты проверяются строго в порядке убывания точности:
  1. `SameFile` (`0.98`) — совпадение `name` (и `qualifier`, если задан) в том же `file`.
  2. `ExplicitImport` (`0.92`) — совпадение по `RawImport` текущего файла (учёт `use`/`import`/алиасов и суффикса пути).
  3. `SameSubsystem` (`0.75`) — единственный кандидат в том же `subsystem_id`.
  4. `UniqueGlobal` (`0.65`) — единственный кандидат во всём графе.
  5. `Ambiguous` (`0.40`, `ambiguous: true`) — несколько кандидатов (например, `new`/`run`/`build` у разных типов/трейтов); привязывается ограниченное число кандидатов (`MAX_AMBIGUOUS_TARGETS`).
- **Обход BFS (`callers` / `callees` / `impact`):**
  - Защита от циклов через `BTreeSet<String>` посещённых `node_id`.
  - Фильтрация рёбер по `confidence >= min_confidence`.
  - `Impact` выполняет обратный BFS (`reverse`) на глубину `depth` и группирует затронутые узлы по `(subsystem_id, file)`.
  - `subsystem_edges(min_confidence)` агрегирует рёбра с `from.subsystem_id != to.subsystem_id` в `BTreeMap<(String, String), usize>`.

### 4.2. Расширение `LanguageAdapter` (`crates/ci-core/src/analysis/lang/mod.rs`)

```rust
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExtractedFileGraph {
    pub imports: Vec<RawImport>,
    pub refs: Vec<UnresolvedRef>,
}

pub trait LanguageAdapter {
    // существующие методы...
    fn extract_references(
        &self,
        _source: &str,
        _ext: &str,
        _file_rel: &str,
        _spans: &[SymbolSpan],
    ) -> ExtractedFileGraph {
        ExtractedFileGraph::default()
    }
}
```

Реализации по волнам:
- `RustAdapter` (`rust.rs`): `use ...` (включая вложенные `{A, B}` и `as`), вызовы `ident(...)`, `path::to::fn(...)`, `obj.method(...)`, `impl Trait for Type`.
- `BraceLangAdapter` (`brace.rs`): `import ... from ...` / `import ...;` / `package`, вызовы и `extends`/`implements` для TS/JS/Go/Java/C#.
- `BslAdapter` (`bsl.rs`): вызовы локальных процедур/функций и квалифицированные вызовы `ОбщийМодуль.Метод(...)` (регистронезависимо, в соответствии с семантикой 1С BSL).
- `KotlinAdapter` (`kotlin.rs`) и `PythonAdapter` (`python.rs`): default-реализация на старте с последующим дооснащением в рамках Волны 1/3 или на усмотрение исполнителя.

### 4.3. Общий кэш графа для `git worktree` (`crates/ci-core/src/analysis/graph_cache.rs`)

- **Вычисление общего ключа:**
  - Вызов `resolve_git_dir(root).map(|g| resolve_common_git_dir(&g))` (`crates/ci-core/src/git.rs`).
  - `common_repo_hash = project_hash(&canonical_common_dir)` (если вне git-репозитория — fallback на `project_hash(root)`).
  - Путь кэша: `StoragePaths::cache_dir/<common_repo_hash>/graph_v1.json`.
- **Формат `GraphCacheFile`:**
  - `ci_core_version: String` (инвалидация при несовпадении версии `ci-core`).
  - `files: BTreeMap<String, FileGraphData>` (индексировано по `rel_path`).
- **Локальный worktree-оверлей:**
  - При загрузке в конкретном worktree для каждого файла из `ScopeFilter` проверяется `(len, modified_nanos)` в `GraphCacheFile`.
  - При промахе stat — проверка `sha256_hex` (если содержимое идентично кэшированному в другом worktree, перепарсинг пропускается и обновляется только локальный stat в памяти).
  - Перепарсиваются **только** реально изменённые или отсутствующие файлы данного worktree.
  - Файл на диске обновляется атомарно (`tempfile` в той же директории + `persist`/`rename`), с удалением несуществующих в `ScopeFilter` путей только при записи из основного дерева или с сохранением консистентности.

### 4.4. Контракт MCP и CLI

#### MCP (`crates/ci-mcp/src/tools.rs`, `handlers.rs`, `server.rs`)

```rust
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct McpGraphParams {
    pub symbol: String,
    #[serde(default)]
    pub mode: Option<String>, // "callers" | "callees" | "impact" (default: "callers")
    #[serde(default)]
    pub file: Option<String>,
    #[serde(default)]
    pub depth: Option<usize>, // default: 2, clamp 1..=5
    #[serde(default)]
    pub min_confidence: Option<f32>, // default: 0.60
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub cursor: Option<String>,
}
```

- Выход проходит через `paginate_content` с `CursorData.query_hash` и стандартным `format_footer`.
- Регистрация операционной и efficiency-телеметрии через `TelemetryScope` (аналогично `context_pack` / `context_search`).

#### CLI (`src/cli/graph.rs`, `src/cli/mod.rs`)

- Команда: `context-init graph <symbol> [--mode callers|callees|impact] [--file <rel>] [--depth 2] [--min-confidence 0.6] [--cursor <cur>]`.

#### Пример компактного вывода

```text
[GRAPH] SymbolGraph::resolve (mode=callers, depth=2, min_conf=0.60)
matches:
  crates/ci-core/src/analysis/graph.rs:142 (fn resolve, subsystem=crates_ci-core_analysis)

callers:
  depth=1:
    <- ContextHandler::graph @ crates/ci-mcp/src/handlers.rs:418 [calls, conf=0.92]
    <- run_graph @ src/cli/graph.rs:51 [calls, conf=0.92]
  depth=2:
    <- ContextInitServer::context_graph @ crates/ci-mcp/src/server.rs:312 [calls, conf=0.98]
    <- Commands::dispatch @ src/cli/mod.rs:241 [calls, conf=0.75]
[truncated: false | stale: false | tokens: 94]
```

При `ambiguous == true` строка дополняется маркером `[ambiguous, conf=0.40]`.

### 4.5. Разбиение на волны реализации

| Волна | Затрагиваемые файлы | Содержание |
| :---: | :--- | :--- |
| **1** | `crates/ci-core/src/analysis/{mod.rs,graph.rs}`, `lang/{mod,rust,brace,bsl}.rs` | Типы `SymbolGraph`, двухфазный резолвер, `extract_references` для Rust/Brace/BSL, `subsystem_edges()`, юнит-тесты. |
| **2** | `crates/ci-core/src/analysis/{mod.rs,graph_cache.rs}`, `crates/ci-core/src/git.rs` | `GraphCacheFile` по `resolve_common_git_dir`, атомарная запись, worktree-оверлей, тесты шаринга между двумя `git worktree`. |
| **3** | `crates/ci-mcp/src/{tools,handlers,server}.rs`, `src/cli/{mod,graph}.rs`, `AGENTS.md` | MCP-инструмент `context_graph`, CLI `context-init graph`, пагинация, телеметрия, интеграционные тесты и обновление документации. |

---

## 5. План верификации

1. **Юнит-тесты резолвера (`ci-core`):**
   - Цепочка приоритетов `SameFile (0.98)` → `ExplicitImport (0.92)` → `SameSubsystem (0.75)` → `UniqueGlobal (0.65)` → `Ambiguous (0.40)`.
   - Коллизия одноимённых методов Rust traits (`new`, `run`, `build`) помечается `ambiguous: true` и отсекается при `min_confidence = 0.60`.
   - Защита от бесконечного цикла при взаимной рекурсии в BFS (`callers` / `callees` / `impact`).
   - Регистронезависимые вызовы процедур/функций и общих модулей в `BslAdapter`.
2. **Тесты worktree-кэша (`ci-core`):**
   - Два `git worktree` одного репозитория разделяют один `graph_v1.json` через `resolve_common_git_dir`; второй worktree даёт cache hit без повторного парсинга неизменённых файлов.
   - Локальная правка файла во втором worktree перепарсивается через оверлей без поломки основного кэша и при чистом `git status`.
3. **Интеграционные тесты MCP и CLI (`ci-mcp`, `tests/`):**
   - `context_graph` во всех трёх режимах (`callers`, `callees`, `impact`), проверка пагинации с `cursor`, отклонение path traversal в `file`, запись `OperationalSignal`/`EfficiencySignal`.
4. **Производительность:**
   - Замер на репозитории `context-init`: холодная сборка графа `< 150 мс`, тёплый запрос в новом `git worktree` `< 30 мс`.

---

## 6. Что остаётся на усмотрение исполнителя (Left to Builder)

- Детали лексической токенизации вызовов и импортов внутри `KotlinAdapter` (`kotlin.rs`) и `PythonAdapter` (`python.rs`).
- Конкретное значение константы `MAX_AMBIGUOUS_TARGETS` (ориентир `3–5` кандидатов на одно неоднозначное ребро).
- Внутренняя детализация сериализации `graph_v1.json` (compact JSON vs pretty JSON) при обязательном сохранении версионирования по `ci_core_version` и атомарной записи.
