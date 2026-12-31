# Архитектура WinExplorer+ (wxp)

Статус: draft v1, 2026-12-13
Область: вариант A — компаньон поверх `explorer.exe`, без инжекта и без патчинга системы.

---

## 1. Принципы

1. **Ядро не знает про Windows.** Домен, сценарии и правила живут в `wxp-core` и тестируются без ОС.
2. **Одна причина для изменения на модуль.** COM, UIA, Win32, файлы, UI — разные адаптеры, а не «utils».
3. **Порты — только на реальных границах.** `Explorer`, `PresetStore`, `SessionStore`, `AliasStore`, `SettingsStore` — все соответствуют реально сохраняемым сущностям. Никаких абстракций «на будущее».
4. **Планирование отдельно от исполнения.** Восстановление = чистая функция `plan()` + исполнитель. Планировщик тестируется таблицами, без Explorer.
5. **Никаких гонок за состояние.** Один владелец UIA (MTA-поток), один писатель файлов (мьютекс), один экземпляр приложения.
6. **Отказ одной вкладки не роняет восстановление.** Ошибки собираются в отчёт, а не всплывают наверх.
7. **Никаких `unwrap`/`expect` в библиотеках, никаких глобальных `static mut`.** `unsafe` — только в `wxp-explorer` с `// SAFETY:`.
8. **UI — сменный адаптер.** Ядро отдаёт события; Slint/D2D можно поменять, не трогая движок.

---

## 2. Границы и зависимости

```
                 ┌────────────────────────────┐
                 │          wxp-cli           │  композиционный корень (M1–M3)
                 │  (позже wxp-desktop, ui)   │
                 └────────────┬───────────────┘
                              │  собирает всё
        ┌─────────────────────┼─────────────────────┐
        ▼                     ▼                     ▼
┌───────────────┐     ┌───────────────┐     ┌───────────────┐
│  wxp-store    │     │ wxp-explorer  │     │   (future)    │
│ JSON, атом.   │     │ COM + UIA +   │     │  wxp-ui       │
│ запись, схемы │     │ Win32         │     │  Slint / D2D  │
└───────┬───────┘     └───────┬───────┘     └───────┬───────┘
        │                     │                     │
        └──────────┬──────────┴─────────────────────┘
                   ▼
          ┌─────────────────┐
          │    wxp-core     │  домен + порты + сценарии
          │  (pure, no OS)  │  serde, thiserror, uuid
          └─────────────────┘
```

Правила зависимостей:

* `core` не зависит ни от чего, кроме `serde`, `thiserror`, `uuid` и фасада `tracing` (только события и спаны, без I/O).
* `store` и `explorer` зависят только от `core`.
* `cli`/`desktop` зависят от всех и являются **единственным** местом, где создаются конкретные реализации.
* `logging` — общий `tracing` init для бинарей (файл + stderr), зависит только от `store` (пути).
* `update` — адаптер автообновления (GitHub Releases API, WinHTTP, проверка SHA-256, запуск установщика); зависит от `anyhow`, `serde`, `serde_json`, `sha2` и `windows`; `unsafe` изолирован в `http.rs` с `// SAFETY:`.
* `windows` (крейт) не протекает в `core`: на границе — newtype'ы `WindowHandle`, `TabSlot`.

Cargo workspace:

```
win-explorer-plus/
├─ Cargo.toml                # [workspace] members, workspace.dependencies
├─ rust-toolchain.toml
├─ rustfmt.toml
├─ clippy.toml
├─ .github/workflows/ci.yml
├─ docs/
│  ├─ research.md
│  ├─ architecture.md        # этот файл
│  └─ roadmap.md
├─ crates/
│  ├─ core/                  # wxp-core
│  ├─ logging/               # wxp-logging (общий init tracing)
│  ├─ store/                 # wxp-store
│  ├─ explorer/              # wxp-explorer
│  ├─ update/                # wxp-update (автообновление: WinHTTP, релизы, SHA-256)
│  ├─ cli/                   # wxp-cli     (бинарь `wxp`)
│  └─ desktop/               # wxp-desktop (бинарь `wxp-desktop`)
└─ xtask/                    # позже: сборка манифеста, релиз (опционально)
```

---

## 3. Домен (`wxp-core::domain`)

### 3.1. Идентификаторы и примитивы

```rust
pub struct WindowHandle(pub NonZeroIsize);   // HWND как число, без windows-типов
pub struct TabSlot { pub window: WindowHandle, pub index: u32 }
pub struct PixelRect { pub x: i32, pub y: i32, pub w: i32, pub h: i32 }
pub struct MonitorId(String);               // "\\.\DISPLAY1"
pub type UnixSeconds = i64;

pub enum Placement { Normal, Maximized, Minimized }
pub enum SessionSource { Auto, Manual }
```

`WindowHandle` — просто значение. Валидность проверяется в адаптере (`IsWindow`), а не в домене.

### 3.2. Локация вкладки

Ключевая сущность: то, что можно сохранить и потом передать в `Navigate2`.

```rust
pub enum Location {
    /// Файловая система: "C:\Users\Ivan", "\\server\share"
    Path(PathBuf),
    /// Пространство имён оболочки: "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}"
    ShellItem(String),
    /// Прямая строка, которую оболочка понимает ("shell:Downloads")
    Raw(String),
}

impl Location {
    pub fn parse(raw: &str) -> Result<Self, LocationError>;
    pub fn as_navigate_arg(&self) -> Cow<'_, str>;
    pub fn kind(&self) -> LocationKind;      // для иконок/отображения
    pub fn same_target(&self, other: &Self) -> bool;  // регистронезависимо, без хвостового '\'
}
```

Почему enum с `Raw`: новые/неизвестные формы не должны теряться при сохранении. `Raw` — страховка, а не свалка.

`as_navigate_arg` для `ShellItem` (и для `Raw`, начинающегося с `::{`) возвращает `shell:::{GUID}`: `Navigate2` не принимает голый `::{GUID}` (`E_INVALIDARG`).

Валидация при `parse`:

* пусто → ошибка;
* `::{GUID}` — проверить форму GUID;
* `shell:` — разрешён;
* абсолютный путь / UNC — разрешён;
* `http(s)://`, `file://` — **запрещены** (не хотим открывать браузер по данным из файла пресета);
* относительные пути — запрещены.

### 3.3. Снимок и пресет

```rust
pub struct TabSnapshot {
    pub location: Location,
    pub title: String,                // наблюдаемое имя, только для UI/диагностики
    pub alias: Option<String>,        // наше имя (переименование)
    pub color: Option<TabColor>,      // наш цвет вкладки
}

pub struct WindowSnapshot {
    pub bounds: Option<PixelRect>,      // нормальное положение (не maximized)
    pub placement: Placement,           // Normal | Maximized | Minimized
    pub monitor: Option<MonitorId>,
    pub active_tab: usize,
    pub tabs: Vec<TabSnapshot>,
}

pub struct SessionSnapshot {
    pub schema: u32,
    pub captured_at: UnixSeconds,
    pub windows: Vec<WindowSnapshot>,
    pub source: SessionSource,          // Auto | Manual
}

pub struct Preset {
    pub schema: u32,
    pub id: Uuid,
    pub name: String,
    pub created_at: UnixSeconds,
    pub updated_at: UnixSeconds,
    pub windows: Vec<WindowSnapshot>,
}
```

Инварианты (проверяются конструктором, не только serde):

* `tabs` непустой, если окно попало в снимок;
* `active_tab < tabs.len()`;
* `name` непустое, ≤ 120 символов, без управляющих символов;
* `bounds` — положительные `w/h`, координаты в пределах `i32`.

Наблюдаемые (не сохраняемые) типы, которые отдаёт адаптер:

```rust
pub struct WindowInfo {
    pub handle: WindowHandle,
    pub bounds: PixelRect,
    pub placement: Placement,
    pub monitor: Option<MonitorId>,
    pub title: String,              // только для диагностики
}

pub struct ObservedTab {
    pub slot: TabSlot,
    pub location: Location,
    pub title: String,              // локализованное имя, не идентификатор
}

pub struct PresetMeta {
    pub id: Uuid,
    pub name: String,
    pub windows: usize,
    pub tabs: usize,
    pub updated_at: UnixSeconds,
}
```

### 3.4. Геометрия и окружение

```rust
pub struct MonitorInfo { pub id: MonitorId, pub work_area: PixelRect, pub dpi: u32, pub primary: bool }
pub struct Environment { pub monitors: Vec<MonitorInfo> }
```

`Environment` передаётся в планировщик **снаружи** — поэтому планировщик чистый и тестируемый.

### 3.5. Слияние и алиасы (задел на живое переименование)

Пресет описывает одно рабочее окно Explorer со всеми его вкладками: `PresetService::save_current`
берёт верхнее не свёрнутое окно (Z-order из `Explorer::windows()`), а `window`-снимок
остаётся в формате `Vec<WindowSnapshot>` ради совместимости со старыми многооконными
пресетами. `PresetService::save_window` сохраняет явно выбранный `WindowHandle`
(проверяя, что окно ещё существует и содержит вкладки). Десктоп при нескольких окнах
показывает модальный picker (`window_picker/`) с окнами в Z-order (верхнее первым),
активной вкладкой/локацией и числом вкладок; при одном окне сохраняет его сразу.
Сессия по-прежнему хранит все окна. Вкладки не имеют стабильных id. При изменении состава нужно сохранять алиасы:

```rust
pub fn reconcile(old: &[TabSnapshot], new: &[TabSnapshot]) -> Vec<Option<usize>>;
// для каждого new[i] возвращает индекс в old (или None), по LCS локаций
pub fn reconcile_locations(old: &[Location], new: &[Location]) -> Vec<Option<usize>>;
```

Функции чистые (`wxp-core::domain::alias`), сравнивают локации через `Location::same_target` (пути без учёта регистра) и покрыты тестами. Сейчас `reconcile_locations` используется в `tab_index.rs` для переноса live-алиасов при вставке/удалении/переупорядочивании вкладок; вставшая на место вкладка сохраняет алиас при навигации (если размер полосы не изменился и слот не сопоставлен с другой позицией). Persisted-формат — schema 2: `AliasSnapshot { schema, aliases: [TabAliasRecord { window, index, location, alias, color }] }` (`aliases.json`); `TabColor` — 8 вариантов; schema 1 читается со старым набором полей.

Общий тип метки вкладки — `TabLabel { alias, color }`; `TabSnapshot` (сессии и пресеты),
`TabAliasRecord` (`aliases.json`) и runtime `TabEntry` используют одни и те же поля и
валидацию. `TabLabels` — lookup по `TabSlot` с проверкой `Location::same_target`:
desktop-кэш `TabCache::labels()` и `AliasesSnapshot` из CLI отдают его в
`SessionService::capture/snapshot` и `PresetService::save_current/save_window`, а
`snapshot_tabs()` переносит alias/color в сохраняемый `TabSnapshot`. При восстановлении
desktop `DesktopSink` применяет метки из `WindowSnapshot` к новым `HWND` через
`apply_snapshot_labels()` и сохраняет `aliases.json`; CLI делает то же через
`persist_restored_labels()`.

---

## 4. Порты (`wxp-core::ports`)

```rust
pub trait Explorer {
    fn windows(&self) -> Result<Vec<WindowInfo>, ExplorerError>;
    fn tabs(&self, w: WindowHandle) -> Result<Vec<ObservedTab>, ExplorerError>;
    fn active_tab(&self, w: WindowHandle) -> Result<Option<usize>, ExplorerError>;

    fn open_window(&self) -> Result<WindowHandle, ExplorerError>;
    fn open_tab(&self, w: WindowHandle) -> Result<TabSlot, ExplorerError>;
    fn navigate(&self, slot: TabSlot, to: &Location) -> Result<(), ExplorerError>;
    fn activate(&self, slot: TabSlot) -> Result<(), ExplorerError>;
    fn close(&self, slot: TabSlot) -> Result<(), ExplorerError>;
    fn set_bounds(&self, w: WindowHandle, r: PixelRect, p: Placement) -> Result<(), ExplorerError>;
    fn focus_window(&self, w: WindowHandle) -> Result<(), ExplorerError>;

    fn environment(&self) -> Result<Environment, ExplorerError>;
}
```

```rust
pub trait PresetStore {
    fn list(&self) -> Result<Vec<PresetMeta>, StoreError>;
    fn load(&self, id: Uuid) -> Result<Option<Preset>, StoreError>;
    fn save(&self, preset: &Preset) -> Result<(), StoreError>;
    fn delete(&self, id: Uuid) -> Result<(), StoreError>;
}

pub trait SessionStore {
    fn load(&self) -> Result<Option<SessionSnapshot>, StoreError>;
    fn save(&self, session: &SessionSnapshot) -> Result<(), StoreError>;
    fn clear(&self) -> Result<(), StoreError>;
}

pub trait AliasStore {
    fn load(&self) -> Result<Option<AliasSnapshot>, StoreError>;
    fn save(&self, snapshot: &AliasSnapshot) -> Result<(), StoreError>;
}

pub trait SettingsStore {
    fn load(&self) -> Result<Settings, StoreError>;
    fn save(&self, settings: &Settings) -> Result<Settings, StoreError>;
}
```

Пять портов покрывают все сохраняемые сущности (`session`, `presets`, `aliases`, `settings`) и
Explorer; `FileAliasStore`/`FileSettingsStore` реализуют порты в `wxp-store`, а UI и CLI
работают через них и core-сервисы. Модель `Settings` (схема, константы, `sanitized()`)
живёт в `wxp-core::settings`, файловый ввод-вывод — в `wxp-store`. Это даёт единый
контракт для будущих export/import и настроек (язык, правила алиасов) без зависимости
`core` от файловой системы.

Осознанно **нет** портов `Clock`, `IdGenerator`, `Logger`. Время — `SystemTime::now()`,
id — `Uuid::new_v4()`, логи — `tracing`. Это не мешает тестам, потому что планировщик
времени не требует.

---

## 5. Сценарии (`wxp-core::services`)

```rust
pub struct SessionService<'a> {
    explorer: &'a dyn Explorer,
    store: &'a dyn SessionStore,
}

impl SessionService<'_> {
    pub fn capture(&self, source: SessionSource) -> Result<SessionSnapshot, SessionError>;
    pub fn snapshot(&self, source: SessionSource, captured_at: UnixSeconds)
        -> Result<SessionSnapshot, SessionError>;
    pub fn restore(&self, s: &SessionSnapshot, p: &RestorePolicy, sink: &dyn RestoreSink)
        -> Result<RestoreReport, SessionError>;
}

pub struct PresetService<'a> {
    presets: &'a dyn PresetStore,
}

impl PresetService<'_> {
    pub fn new(presets: &dyn PresetStore) -> Self;

    // только хранилище — Explorer не нужен:
    pub fn list(&self) -> Result<Vec<PresetMeta>, PresetError>;
    pub fn get(&self, id: Uuid) -> Result<Preset, PresetError>;
    pub fn resolve(&self, query: &str) -> Result<Uuid, PresetError>;
    pub fn rename(&self, query: &str, new_name: &str) -> Result<Preset, PresetError>;
    pub fn delete(&self, query: &str) -> Result<PresetMeta, PresetError>;
    pub fn set_alias(&self, query: &str, tab_index: usize, alias: Option<&str>)
        -> Result<Preset, PresetError>;

    // требуют Explorer:
    pub fn save_current(&self, explorer: &dyn Explorer, name: &str) -> Result<Preset, PresetError>;
    pub fn save_window(&self, explorer: &dyn Explorer, name: &str, window: WindowHandle)
        -> Result<Preset, PresetError>;
    pub fn restore(&self, explorer: &dyn Explorer, query: &str,
        p: &RestorePolicy, sink: &dyn RestoreSink) -> Result<RestoreReport, PresetError>;
}
```

Захват состояния живёт в одной `pub(crate)`-функции `capture_snapshot`: её используют и
`SessionService` (с сохранением в `session.json`), и `PresetService::save_current`.

Оба сервиса восстанавливают окна через **одну** функцию
`restore_windows(explorer, &[WindowSnapshot], policy, sink)` — логика восстановления не дублируется.
Планировщик и исполнитель разнесены по модулям `services/restore/plan.rs` и
`services/restore/execute.rs`.

Метки вкладок (алиасы и цвета) обслуживает `LabelService` (`services/labels.rs`) поверх
порта `AliasStore`: загрузка `TabLabels`, сохранение записей и перенос меток при restore
выполняются одинаково для CLI и desktop. Чистое согласование live-меток между обновлениями
кэша вкладок — `reconcile_live_labels` в `domain/alias.rs`; UI хранит только кэш и
вызывает доменную функцию. Это точка расширения для правил автоназначения алиасов и
bulk reset без дублирования логики в UI.

Разрешение ссылки на пресет (`resolve`): точное имя без учёта регистра → полный UUID →
hex-префикс UUID (дефисы игнорируются, минимум 4 символа). Неоднозначный префикс —
`PresetError::Ambiguous { matches }`, CLI печатает кандидатов и выходит с кодом 2.
Дубли имён (без учёта регистра) запрещены в `save_current`, `save_window` и `rename`.
`save_window` проверяет, что выбранное окно ещё живо и содержит вкладки (иначе
`PresetError::WindowUnavailable`), и берёт геометрию из совпадающего `WindowInfo`.
`save_current` остаётся для CLI и сохраняет верхнее не свёрнутое окно.
`set_alias` принимает сквозной 0-based индекс вкладки по всему пресету.

Автоснимок: `AutosaveTracker` (чистая машина состояний, время передаётся снаружи) сравнивает
снимок с последним сохранённым, игнорирует пустой список окон и возвращает `Save` только после
`debounce` стабильности. Поток-монитор в `desktop` опрашивает Explorer с `poll_interval`,
обновляет строку статуса трея и сохраняет снимок через `FileSessionStore`; во время действий
пользователя (restore/save) монитор приостановлен флагом `busy`.

### 5.1. Планировщик восстановления (чистый)

```rust
pub fn plan_restore(windows: &[WindowSnapshot], env: &Environment) -> RestorePlan;

pub struct RestorePlan { pub windows: Vec<PlannedWindow>, pub warnings: Vec<Warning> }
pub struct PlannedWindow {
    pub bounds: PixelRect,
    pub placement: Placement,
    pub tabs: Vec<Location>,
    pub active_tab: usize,
    pub monitor: Option<MonitorId>,
}
```

Что делает `plan` (и что покрыто тестами):

* окна с 0 вкладок и пустыми локациями отбрасываются с `Warning`;
* координаты клампятся в рабочую область (монитор пропал → primary);
* `active_tab` клампится к диапазону;
* `placement = Minimized` превращается в `Normal` при восстановлении (иначе окно не видно);
* дубликаты локаций сохраняются (это нормально: две вкладки на одну папку);
* пустой план → ошибка `NothingToRestore`.

### 5.2. Исполнение и отчёт

```rust
pub struct RestorePolicy {
    pub restore_bounds: bool,      // default true
    pub activate_last: bool,       // default true
}

pub trait RestoreSink {
    fn window_started(&self, i: usize, total: usize) {}
    fn window_opened(&self, i: usize, handle: WindowHandle) {}
    fn tab_opened(&self, w: usize, t: usize, total: usize) {}
    fn warning(&self, w: &Warning) {}
    fn finished(&self, report: &RestoreReport) {}
}

pub struct RestoreReport {
    pub windows_ok: usize,
    pub windows_failed: usize,
    pub tabs_ok: usize,
    pub tabs_failed: usize,
    pub failures: Vec<RestoreFailure>,  // с контекстом: окно, вкладка, локация, причина
    pub elapsed: Duration,
}
```

Правила исполнителя:

* каждый шаг идемпотентен с точки зрения «не сломать систему»: не закрываем чужие окна, не трогаем вкладки вне плана;
* ошибка или таймаут на шаге (окно, вкладка, навигация) → `RestoreFailure`, идём дальше;
* если окно умерло между шагами (`IsWindow == false`) — фиксируем и пропускаем;
* навигация по вкладке, которая не загрузилась, оставляет вкладку как есть (Home) и попадает в отчёт;
* отмена: пока не нужна (CLI-операция короткая); при появлении UI добавим `Arc<AtomicBool>`, проверяемый между шагами.

---

## 6. Адаптер Explorer (`wxp-explorer`)

### 6.1. Состав

```
wxp-explorer/
├─ src/lib.rs      // фасад: ExplorerClient, ComGuard, probe
├─ src/client.rs   // ExplorerClient: поток-воркер + mpsc-канал (sync API), impl Explorer
├─ src/worker.rs   // MTA-воркер: Worker (Uia + ComGuard), таймауты, ретраи
├─ src/com.rs      // ComGuard, IShellWindows, IWebBrowser2, IShellFolderViewDual, Navigate2
├─ src/uia.rs      // IUIAutomation: TabView (BFS + кеш), TabItem, AddButton, CloseButton, WindowPattern
├─ src/win32.rs    // CabinetWClass + фильтр explorer.exe, rect/placement, мониторы, DPI, focus
└─ src/probe.rs    // read-only диагностика для `wxp doctor`
```

Воркер принимает не перечисление команд, а замыкания `Box<dyn FnOnce(&mut Worker) + Send>`:
`ExplorerClient::call` упаковывает операцию, отправляет её в канал и ждёт ответ
через одноразовый канал. Это избавляет от десятка почти одинаковых вариантов
`enum Command` и не пропускает `UIElement` наружу из потока.

### 6.2. Почему worker-поток

UIA нельзя вызывать с UI-потока: один медленный запрос подвешивает интерфейс. Поэтому:

* `ExplorerClient` — тонкий `Send + Sync` фасад, методы блокирующие;
* внутри — `std::sync::mpsc` канал команд и `recv_timeout`;
* worker инициализирует COM как **MTA**, создаёт `IUIAutomation` один раз;
* `IUIAutomation2::SetConnectionTimeout/SetTransactionTimeout` = 2 c, чтобы не зависнуть навсегда;
* команды крупные (`ListTabs`, `CreateTab+Navigate`), чтобы не гонять round-trip на каждое свойство;
* при `Shutdown` — join; при падении worker'а клиент возвращает `WorkerDead`, приложение показывает ошибку и перезапускает клиента.

**Кеш `TabView`:**

* ключ — `HWND`; значение — UIA-элемент `TabView` + время последней валидации;
* первый поиск — BFS по `TreeScope::Children` (~170 мс), дальше 1–17 мс;
* инвалидация — по `StructureChanged` (если подключим события) или по провалу запроса (элемент исчез);
* **никогда** не делать `FindAll(Descendants)` от окна: это ~2 с.

### 6.3. Источники данных

| Данные | Источник | Почему |
|---|---|---|
| Список окон | `EnumWindows` + `CabinetWClass` + PID `explorer.exe` + наличие в `IShellWindows` | отсекаем чужие окна и клоны |
| Список вкладок, порядок | `IShellWindows` (элементы с одним `HWND`) | 2–20 мс, канонические пути |
| Путь вкладки | `Document.Folder.Self.Path` | работает и для `::{CLSID}` |
| Активная вкладка | UIA `SelectionItemPattern.IsSelected` | других способов нет |
| Прямоугольники вкладок | UIA `BoundingRectangle` (`tab_bounds`) | для hover-тултипа |
| Геометрия полосы вкладок | UIA `TabView` frame (`tab_view_rect`) | оверлей; сетка вкладок и «+» считаются адаптивно в desktop |
| Создать вкладку | UIA `AddButton.Invoke()` | публичный путь |
| Перейти | `IWebBrowser2::Navigate2` | не зависит от фокуса и раскладки |
| Закрыть | UIA `CloseButton` этой вкладки | закрывает именно её |
| Позиция окна | `GetWindowRect` + `GetWindowPlacement` | maximized/minimized |

Важно: **активная вкладка** требует UIA. Если UIA недоступен (например, Explorer elevated), capture всё равно работает, `active_tab = 0` + warning.

### 6.4. Ожидание появления окна/вкладки

Никаких фиксированных `sleep`. Только:

```rust
fn wait_for<F: FnMut() -> bool>(timeout: Duration, step: Duration, f: F) -> bool;
```

* окно: раз в 20 мс сравниваем множество `HWND` до/после `open_window`;
* вкладка: раз в 15–20 мс сравниваем число shell-browser'ов у `HWND`;
* NB: между `Invoke(AddButton)` и появлением записи ~400 мс — это норма, не баг.

### 6.5. Ограничения (фиксируем в коде как `Unsupported`)

* перетаскивание вкладок (reorder) — нет API;
* переименование в родной полосе — нет API;
* работа с окнами Explorer, запущенными от администратора, — UIA может быть недоступен;
* `TabView` внутри — WinUI 3; при смене разметки возможен fallback на клавиатуру (`SendInput`: Ctrl+T / Ctrl+W / Ctrl+Tab). Fallback реализуем только когда понадобится, но интерфейс порта это допускает.

### 6.6. Проверенные ловушки (заложены в код)

* `Navigate2` не принимает голый `::{CLSID}` (`E_INVALIDARG`) — только `shell:::{CLSID}`.
* Опциональные `VARIANT*` в `Navigate2` нельзя передавать как `nullptr` —
  stub отвечает `0x800706F4`. Передаём настоящие пустые `VARIANT`.
* Только что созданная вкладка ещё грузит стартовую страницу и может вернуть
  `ERROR_BUSY` (`0x800700AA`) — `Worker::navigate` повторяет вызов каждые 80 мс до 4 с.
* `WM_CLOSE` у многовакладочного окна закрывает активную вкладку, а не окно.
  Для закрытия окна целиком — UIA `WindowPattern.Close` (`ExplorerClient::close_window`,
  вне порта `Explorer`).
* Свёрнутое окно может не отдавать XAML-полосу вкладок через UIA — активная
  вкладка тогда `None`, снимок не падает; `Worker::activate/close` временно
  восстанавливает такое окно через `SW_SHOWNOACTIVATE` (без активации), иначе
  UIA не находит `TabView`.
* `explorer.exe /n,...` из стороннего процесса на проверенной машине создаёт
  отдельный процесс `explorer.exe` (~200 МБ), который завершается через
  несколько минут после закрытия окна; см. `metrics.md`.
* `shell_handles()` — лёгкое перечисление только HWND для поллинга появления
  окна/вкладки; `shell_entries()` — полное (имя + `LocationURL` с percent-decode,
  а `Document.Folder.Self.Path` только для виртуальных папок).
* `Worker` держит короткоживущий кэш `ShellEntry` (150 мс): `windows()`/`tabs()`/
  `tab_index_entries()` одного цикла monitor'а переиспользуют один проход
  `IShellWindows` (0–1 мс вместо 14–16 мс), а любые мутации (`open_window`,
  `open_tab`, `navigate`, `close`, `close_window`) сбрасывают кэш сразу.
* `ExplorerClient::tab_bounds()` (вне порта `Explorer`) читает `BoundingRectangle`
  элементов `TabItem` через `UIA` на MTA-воркере; используется hover-тултипом
  алиасов (и пригодится будущему оверлею).

---

## 7. Хранилище (`wxp-store`)

### 7.1. Раскладка

```
%APPDATA%\WinExplorerPlus\
├─ settings.json
├─ session.json
├─ aliases.json           # live-алиасы/цвета вкладок: window + index + location + alias + color
├─ sessions\              # ring из 5 последних: <millis>-<seq>.json
├─ presets\
│  └─ <uuid>.json         # один файл на пресет, имя = id
├─ logs\
│  └─ wxp.log
├─ updates\               # скачанные и проверенные установщики обновлений
└─ corrupt\               # битые файлы, перемещаются сюда
```

`settings.json` создаётся с дефолтами при первом запуске. `session.json` — последний автоснимок (для восстановления после ребута). Каталог `updates\` создаётся в `Paths::ensure()`; туда `wxp-update` пишет установщик `WinExplorerPlus-<version>-x64-setup.exe` через `.part` с потоковым SHA-256 и атомарным переименованием только после проверки хеша (лимит 200 МиБ; при ошибке `.part` удаляется).

### 7.2. Атомарная запись

```
write <path>.tmp  →  flush + sync_all  →  copy <path> to <path>.bak  →  rename(<path>.tmp, <path>)
```

* `std::fs::rename` на Windows — это `MoveFileExW(MOVEFILE_REPLACE_EXISTING)`, замена атомарна в пределах тома;
* `.bak` — best effort: если копия не удалась, запись всё равно продолжается (с warning в лог);
* `session.json` читается с fallback на `.bak`; файлы пресетов читаются из основного файла, а битый/невалидный файл сначала уходит в `corrupt/` (и только потом возвращается ошибка / пропускается в `list`);
* `clear()` у сессии и `delete()` у пресета удаляют и основной файл, и `.bak`, чтобы удалённое не «воскресло»;
* схема: поле `"schema"`; текущие версии и правила эволюции — в 7.2.1.

#### 7.2.1. Политика эволюции схем

* Каждый сохраняемый JSON начинается с поля `"schema": <u32>`. Сейчас:
  `session.json` и файлы пресетов — `SCHEMA_VERSION = 1`, `settings.json` —
  `SETTINGS_SCHEMA = 2`, `aliases.json` — `ALIAS_SCHEMA_VERSION = 2`.
* Номер схемы монотонно растёт. Любое изменение сохранённого контракта (новое
  обязательное поле, удаление или переименование поля, смена смысла/формата)
  увеличивает `schema`; для каждого шага `N-1 -> N` в читателе есть миграция и
  legacy-тест в `wxp-store`.
* В рамках одной схемы допустимы только аддитивные обратносовместимые
  изменения: новые необязательные поля с `#[serde(default)]`; неизвестные поля
  в известной схеме игнорируются `serde`.
* Читатель принимает `schema <= текущей`: применяет миграции (сейчас
  legacy-поля закрываются `#[serde(default)]`) и нормализует модель в памяти до
  текущей `schema`. Запись всегда идёт с текущей `schema`, поэтому файл
  обновляется при следующем сохранении; само чтение файл не переписывает.
* Файл без поля `schema` считается легаси-файлом той же формы: отсутствующие
  поля получают значения по умолчанию.
* `schema > текущей` — ошибка `StoreError::SchemaTooNew`: файл не читаем, не
  перезаписываем и не отправляем в `corrupt/`. `list()` пресетов возвращает
  `SchemaTooNew`, если встретил такой файл.

### 7.3. Согласованность

* `presets/` — источник правды, без индекса (list = чтение директории);
* имя файла = UUID, не зависит от отображаемого имени; при `list` читаются только `*.json` (`.bak` и посторонние файлы игнорируются);
* пресет валидируется при записи и при чтении; невалидный или нечитаемый файл уходит в `corrupt/`, `list` продолжает работать с остальными;
* запрет дублей имён пресетов — на уровне сервиса, не хранилища (сравнение без учёта регистра после trim);
* история сессий: `save()` пишет копию в `sessions/<millis>-<seq>.json` и удаляет самые старые файлы, оставляя `history_limit` снимков (по умолчанию 5, `SESSION_HISTORY_LIMIT`; настраивается в `settings.json`); `history()` возвращает записи от новых к старым и пропускает нечитаемые файлы;
* один писатель: `cli` и `desktop` могут писать одновременно (например, `wxp preset save` при
  запущенном трее); запись атомарна, побеждает последний. Named mutex вокруг записи не вводили —
  вернёмся к этому, если появятся конкурентные сценарии, где «последний победитель» недостаточно;

### 7.4. Скорость

* пресеты читаются лениво (список — только метаданные из файлов; файлов единицы, это < 5 мс);
* автоснимок — не чаще дебаунса (500 мс), запись < 2 мс;
* ничего не держим в памяти «на всякий случай».

---

## 8. Платформа: трей-приложение (`wxp-desktop`)

```
crates/desktop/src/
├─ main.rs            // windows-subsystem бинарь: DPI awareness, single instance (named mutex),
│                     // регистрация сообщения «показать настройки», скрытое окно трея, message loop
├─ app/               // App (GWLP_USERDATA), разбитый по ответственности:
│                     // mod.rs (состояние, жизненный цикл), tray_menu.rs (меню и команды),
│                     // actions.rs (фоновые restore/save/preset + payload-структуры),
│                     // palette.rs (мост палитры), settings.rs (мост настроек),
│                     // views.rs (тост прогресса), updates.rs (обновления),
│                     // startup.rs (prompt после ребута), window_proc.rs (tray_wnd_proc)
├─ monitor.rs         // поток автоснимка: poll → AutosaveTracker → session.json, статус трея,
│                     // обновление кэша вкладок для открытой палитры
├─ palette/           // окно палитры: mod (Win32/жизненный цикл), layout, hit_test,
│                     // state (ввод/редактор алиаса), render (Direct2D/DirectWrite)
├─ alias_tooltip.rs   // отдельный поток + no-activate popup: hover-тултип алиаса
├─ tab_index.rs       // общий кэш вкладок, live-алиасы/цвета (LCS reconcile), фильтрация,
│                     // команды `>`
├─ tab_overlay/       // оверлей полосы вкладок: mod (wiring), window/host (Win32/хуки/
│                     // цикл), layout+hittest, state, render, app/actions, alias_editor
├─ folder_icon.rs     // нативная иконка папки Windows (`SIID_FOLDER`) → premultiplied BGRA
├─ app_icon.rs        // логотип из встроенного ресурса: HICON для трея/окон, BGRA для Direct2D
├─ tab_colors.rs      // RGB-палитра 8 цветов вкладок и дефолтный цвет папки
├─ tray.rs            // Shell_NotifyIconW: иконка, tooltip, balloon-уведомления
├─ settings_window/   // окно настроек: mod, layout, hit_test, state, render, paint — Direct2D/DirectWrite
├─ restore_progress/  // тост прогресса восстановления: mod, layout, state, render
├─ message_dialog/    // подтверждения/алерты: mod, layout, hit_test, state, render
├─ window_picker/     // выбор окна для пресета: mod, layout, hit_test, state, render
├─ overlay_menu_view/ // popup контекстного меню: mod, state, render (раскладка — overlay_menu.rs)
├─ hotkey.rs          // глобальный хоткей: VK ↔ имя клавиши, модификаторы, Register/UnregisterHotKey
├─ location_text.rs   // человекочитаемая локация вкладки для вторичных строк UI (без raw CLSID)
├─ autostart.rs       // HKCU\...\Run, значение WinExplorerPlus, `"exe" --background`
├─ clipboard.rs       // копирование текста в буфер обмена (Win32 clipboard API)
├─ status.rs          // потокобезопасная строка статуса + PostMessage(WM_APP_STATUS)
├─ updater.rs         // фоновый и ручной поток проверки обновлений: wxp-update,
│                     // WXP_UPDATE_INITIAL_DELAY_MS, 24 ч, WM_APP_UPDATE (Box<UpdateEvent>)
├─ messages.rs        // WM_APP_* идентификаторы
└─ win.rs             // wide(), HWND ↔ isize, focus(), open_path()
```

* Долгие операции (восстановление, сохранение) идут в отдельных потоках через
  `Arc<ExplorerClient>`; флаг `busy` (compare_exchange + RAII-guard) не даёт запускать их
  параллельно и приостанавливает автоснимок. UI-поток не блокируется.
* Потоки общаются с окном трея только через `PostMessageW`: `WM_APP_STATUS` (обновить
  tooltip из общей строки), `WM_APP_NOTIFY` (показать уведомление; указатель на
  `Box<NotifyPayload>` передаётся через lParam и освобождается в WndProc), `WM_APP_TRAY`
  (клик по иконке), `WM_APP_PROMPT_RESTORE` (стартовый вопрос после ребута),
  `WM_APP_RESTORE_PROGRESS` (обновить тост прогресса восстановления; `Box<RestoreProgressEvent>`
  в lParam, освобождается в WndProc), `WM_APP_SAVE_PRESET_CANDIDATES` (фоновый сбор окон
  для сохранения пресета завершён; `Box<SavePresetCandidates>` в lParam несёт список окон и
  `BusyGuard`, освобождается в WndProc), `WM_APP_UPDATE` (результат проверки/загрузки
  обновления; `Box<UpdateEvent>` в lParam, освобождается в WndProc).
* Прогресс восстановления (`restore_progress/`): маленькое topmost no-activate окно
  `WxpRestoreProgress` (`WS_POPUP`, `WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE`,
  `WM_MOUSEACTIVATE=MA_NOACTIVATE`, `WM_NCCALCSIZE=0`, `WM_NCHITTEST=HTCLIENT`) в правом
  нижнем углу рабочей области primary-монитора (`SPI_GETWORKAREA`, отступ 24 DIP, clamp)
  с масштабированием по DPI (`GetDpiForSystem` / `WM_DPICHANGED`). Программный
  Direct2D/DirectWrite-рендер в тёмной/светлой теме с DWM `DWMSBT_TRANSIENTWINDOW`:
  заголовок, строка деталей с многоточием и закруглённый прогресс-бар (accent, при
  ошибке красный, по завершении полный). Воркер restore шлёт `RestoreProgressEvent::{Update,
  Finished}`; `Finished` взводит таймер автоскрытия 1800 мс (`WM_TIMER`), новое
  восстановление сбрасывает состояние и снимает старый таймер; при `WM_CLOSE`/shutdown окно
  уничтожается. Сбой создания окна логируется и не прерывает restore (статус трея и
  уведомления работают как раньше).
* `settings.json` (`wxp_store::Settings`): `autosave.{enabled, poll_interval_ms, debounce_ms, history_limit}`,
  `startup.{prompt_restore, start_minimized}`, `hotkey.{ctrl, alt, shift, win, key}`
  (схема 2; в файлах схемы 1 отсутствующий `hotkey` получает дефолт
  `Ctrl+Shift+E`, регистронезависимый ключ нормализуется, пустой набор
  модификаторов или неизвестная клавиша откатываются к дефолту); `poll_interval_ms` нормализуется к пресетам
  `AUTOSAVE_INTERVAL_OPTIONS_MS` (10 с / 30 с / 60 с / 5 мин), остальные значения клампятся
  (`MIN_SNAPSHOT_LIMIT..MAX_SNAPSHOT_LIMIT`), битый JSON уходит в `corrupt/` и заменяется
  дефолтами. Галочка autostart читает/пишет реестр, а не `settings.json`; при
  `start_minimized = false` без флага `--background` приложение открывает окно настроек
  при запуске, а команда автозапуска пишется без `--background`.
* Глобальный хоткей (`hotkey.rs`, `app/hotkey.rs`): при старте регистрируется
  `settings.hotkey`; при ошибке `RegisterHotKey` (комбинация занята другим
  приложением) показывается трей-уведомление с текстом конфликта и подсказкой
  выбрать другой хоткей в настройках. Сохранение настроек с новой комбинацией
  сначала снимает старую и пробует зарегистрировать новую; при конфликте
  возвращает старую, показывает модальный диалог ошибки и не сохраняет файл
  (окно настроек остаётся открытым). Пункт трея «Open palette» показывает
  текущую комбинацию.
* Автообновление (`updater.rs`, `wxp-update`): при старте (если не `WXP_UPDATE_DISABLE=1`)
  запускается останавливаемый поток `wxp-update-auto`: ждёт 10 с (`WXP_UPDATE_INITIAL_DELAY_MS`
  для тестов), проверяет последний GitHub Release (по умолчанию
  `https://api.github.com/repos/zoom1fy/win-explorer-plus/releases/latest`), скачивает и
  проверяет `WinExplorerPlus-<version>-x64-setup.exe` по `SHA256SUMS.txt` в `updates/`
  (`.part`, потоковый SHA-256, лимит 200 МиБ, переиспользование уже скачанного файла с
  совпавшим хешем), затем шлёт `WM_APP_UPDATE` в окно трея и ждёт 24 ч. Ошибки авто-проверки
  только логируются; ручная проверка (`Check for updates`, пункт disabled пока идёт
  проверка/загрузка, флаг `AtomicBool`) показывает уведомление об актуальности или ошибке.
  Готовый апдейт хранится в `App` (`ReadyUpdate`) и добавляет в меню
  `Install update vX.Y.Z`; в настройках (`i` → About → Updates) есть кнопка
  `Check for updates`/`Install update`, а строка версии показывает доступное обновление.
  После подтверждения (`message_dialog::confirm`) вызывается
  `wxp_update::launch_installer` с `/VERYSILENT /SUPPRESSMSGBOXES /NORESTART`, затем
  `WM_CLOSE` штатно останавливает потоки (включая `UpdateHandle::stop`/join).
  `launch_installer` копирует текущий исполняемый файл в `updates/wxp-update-helper-*.exe`
  и запускает его отсоединённым helper-процессом (`--wxp-update-finish <pid> <exe>`):
  helper ждёт завершения установщика через `OpenProcess`/`WaitForSingleObject` и
  перезапускает установленный `wxp-desktop.exe` (в том числе для старых установщиков,
  не знающих про `/RELAUNCH=1`).
  WinHTTP-запросы идут через `windows` (`Win32_Networking_WinHttp`) с RAII-закрытием
  дескрипторов, таймаутами 10/10/10/30 с, редиректами только HTTPS→HTTPS и проверкой
  статуса 200. Для локальных тестов: `WXP_UPDATE_API_URL` (plain http разрешён только при
  явном `http://` override или `WXP_UPDATE_ALLOW_HTTP=1`), `WXP_UPDATE_DISABLE=1`,
  `WXP_UPDATE_INITIAL_DELAY_MS`. CLI-команды `wxp update check [--json]` и
  `wxp update install [--yes]` используют тот же `wxp-update`.
* Окно настроек (`settings_window/`): безрамочный `WS_POPUP | WS_THICKFRAME`
  с DWM `DWMSBT_TRANSIENTWINDOW`, `DWMWCP_ROUND`, `DwmExtendFrameIntoClientArea` и
  прозрачным Direct2D clear; контент рисуется Direct2D/DirectWrite (Segoe UI Variable
  с fallback) — карточки-переключатели autostart, start minimized, restore prompt и autosave,
  stepper-строки autosave interval (варианты 10 с / 30 с / 60 с / 5 мин) и snapshot limit
  (кнопки `-`/`+`, `Left`/`Right` с клавиатуры; snapshot limit доступен всегда),
  карточка Data folder с кнопками Open folder / Copy path (открытие папки через `ShellExecuteW`,
  копирование пути в буфер обмена), строка Global hotkey (клик/Enter/Space запускает
  захват комбинации: модификаторы читаются `GetKeyState`, поддерживаются буквы,
  цифры, `F1`–`F24` и именованные клавиши, `Esc` отменяет захват, `WM_SYSKEYDOWN`/`WM_SYSCHAR`
  обрабатываются для Alt-комбинаций; на время захвата текущий хоткей снимается
  с регистрации и возвращается после захвата/отмены/потери фокуса/закрытия окна),
  подсказка хоткеев и кнопки Cancel/Save; состояния наведения/фокуса и hit-testing
  считаются в DIP и масштабируются по DPI (`WM_DPICHANGED`), заголовок перетаскивает
  окно (`WM_NCHITTEST=HTCAPTION`), `Tab`/`Shift+Tab`/`Space`/`Enter`/`Esc`
  обрабатываются в `settings_wnd_proc` (поэтому `IsDialogMessageW` в главном цикле
  больше не нужен).
* Сохранение пресета (`window_picker/`, `app/actions.rs`): `Save current window as preset`
  (палитра `>` и меню трея) запускает фоновый сбор окон через `collect_candidates`
  (`Explorer::windows()` в Z-order, только окна с вкладками, активная вкладка/локация через
  `location_text::display_location`, число вкладок, пометка Minimized). При 0 окнах —
  уведомление об ошибке; при 1 окне — сохранение без диалога; при 2+ окнах — модальный
  `WxpWindowPicker` (borderless Direct2D/DirectWrite, DWM transient/round, тема и accent
  палитры, Segoe UI Variable + fallback, DPI `WM_DPICHANGED`, owner отключается на время
  показа): строки с заголовком активной вкладки, локацией и числом вкладок, верхнее окно
  выбрано по умолчанию и помечено `Topmost`; `Up/Down/Home/End/PgUp/PgDn`, `Enter`
  подтверждает, `Esc` отменяет, `Tab`/`Shift+Tab` переключают фокус (список/Cancel/Save),
  мышь выбирает строку, двойной клик подтверждает, колесо прокручивает список. После
  подтверждения (или сразу для одного окна) фоновый поток вызывает
  `PresetService::save_window` с автоименем `Preset YYYY-MM-DD HH-MM-SS` и суффиксом
  `(2)..(10)` при совпадении имени; если окно исчезло до сохранения, приходит понятное
  уведомление об ошибке. `BusyGuard` удерживается на время выбора и сохранения.
* Подтверждения и алерты (`message_dialog/`): `MessageBoxW` заменён на `WxpMessageDialog`
  с тем же DWM backdrop/темой и Direct2D/DirectWrite-вёрсткой. Виды: `Confirm`
  (акцентный `?`, например восстановление сессии после ребута), `Destructive`
  (красные `!`/кнопка, удаление пресета), `Error` (красный `!`, OK; ошибки
  сохранения и фатальный сбой запуска). Высота вычисляется по метрикам
  `IDWriteTextLayout` с переносом текста; модальный цикл в `show()` отключает
  владельца на время показа, затем возвращает фокус; поддерживаются мышь,
  `Tab`/`Space`/`Enter`/`Esc`, X и перетаскивание за заголовок. При отказе создать
  кастомное окно используется нативный `MessageBoxW` как fallback.
* Палитра (`palette/`, `tab_index.rs`): скрытое `WS_POPUP`-окно
  (`WxpPaletteWindow`, `WS_EX_TOOLWINDOW | WS_EX_TOPMOST`, `WM_NCCALCSIZE` без рамки,
  `WM_NCHITTEST=HTCLIENT`); по глобальному хоткею (по умолчанию `Ctrl+Shift+E`,
  `RegisterHotKey` на окне трея) или
  пункту меню показывается в верхней части монитора с курсором. Отрисовка —
  Direct2D и DirectWrite (Segoe UI Variable с fallback на Segoe UI), DWM transient
  backdrop (`DWMSBT_TRANSIENTWINDOW`), `DWMWCP_ROUND`,
  `DWMWA_USE_IMMERSIVE_DARK_MODE`, `DwmExtendFrameIntoClientArea`; тема и accent
  читаются при каждом открытии. Render target — программный
  (`D2D1_RENDER_TARGET_TYPE_SOFTWARE`): это экономит ~45 МБ private bytes по
  сравнению с D3D11-устройством для маленького всплывающего окна. Ввод: `WM_CHAR`
  (поиск), `WM_KEYDOWN` (навигация, `Ctrl+Del`, `Del` на пресете, `F2`, `Esc`),
  `WM_LBUTTONUP`/`WM_MOUSEWHEEL`; `WM_ACTIVATE(WA_INACTIVE)` скрывает палитру при
  потере фокуса, `TIMER_CARET` мигает курсором. `F2` открывает inline-редактор
  алиаса выбранной вкладки в строке поиска (Enter сохраняет, Esc отменяет, пустое
  значение снимает алиас); во время редактирования фоновые refresh не перестраивают
  список, а Enter/Ctrl+Del игнорируются. В режиме `>` каждый пресет показан одной
  строкой «Preset: имя (Nt)» (действия не дублируются): `Enter` восстанавливает,
  `F2` открывает тем же inline-полем редактор имени (Enter сохраняет, Esc
  возвращает к списку), `Del`/`Ctrl+Del` удаляет с подтверждением; подменю каждого
  пресета в меню трея («Restore» / «Rename…» / «Delete…») и `PresetService::rename`/
  `delete` используют те же обработчики. Цвет вкладки
  показан квадратным swatch, активная — accent-точкой (текст не заходит под
  индикаторы); при >8 строках справа рисуется скроллбар, длинный запрос показывает
  хвост с курсором, а режим редактирования подчёркивается accent-линией.
* Кэш вкладок (`TabIndex = Arc<Mutex<TabCache>>`, `TabCache { tabs, pending_aliases, revision }`)
  заполняется в `monitor.rs`: `refresh_index` вызывает `tab_index_entries()` одним
  заданием воркера (один проход `IShellWindows` + один UIA-запрос `active_tab` на
  окно). При открытии палитра сразу показывает кэш и запускает фоновое обновление;
  пока палитра открыта или жив поток оверлея, monitor обновляет кэш каждый poll и при
  открытой палитре шлёт `WM_APP_PALETTE_REFRESH`. Во время восстановления
  `DesktopSink` дополнительно обновляет кэш в `window_opened` (сразу после
  `open_window`, до применения bounds и вкладок), `tab_opened` и `finished`, чтобы
  оверлей прикрепился к новому окну уже во время restore, а не ждал следующего poll
  monitor. `revision` растёт только при
  реальном изменении состава/заголовков/активности/меток. `merge_aliases` переносит
  алиасы и цвета по LCS (`reconcile_locations`) и применяет записи
  `pending_aliases`, загруженные из `aliases.json` при старте, сопоставляя их по
  `(window, location)`; неотработанные записи окон, которых сейчас нет, остаются в
  очереди. Набор live-алиасов и цветов сохраняется атомарно при `F2`/`F3`, закрытии
  вкладки и скрытии палитры. Периодический refresh палитры (`Palette::set_tabs`)
  обновляет только вкладки из кэша и не перечитывает `session.json`/`presets/*.json`
  с диска; если вкладки не изменились, фильтрация и перерисовка не запускаются.
* **Оверлей-полоса вкладок** (`tab_overlay/`, `tab_colors.rs`): отдельный поток
  `wxp-tab-overlay` создаёт на каждое видимое окно Explorer borderless popup
  `WxpTabOverlay` (`WS_POPUP | WS_THICKFRAME`, `WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`,
  `WM_NCHITTEST=HTCLIENT`, `WM_MOUSEACTIVATE=MA_NOACTIVATE`), назначает владельцем
  это окно Explorer через cross-process `SetWindowLongPtrW(GWLP_HWNDPARENT)` (при
  отказе — Z-order fallback), оставляет его отдельным top-level окном (чтобы
  перекрывать XAML-контент вкладок Explorer, который рисуется поверх дочерних
  HWND) и применяет только `DWMWA_USE_IMMERSIVE_DARK_MODE`, `DWMWCP_DONOTROUND` и
  `DWMWA_BORDER_COLOR` без DWM system backdrop и `DwmExtendFrameIntoClientArea`:
  Mica-фон на непрозрачном попапе при live-resize заставлял DWM отставать на шаг
  перетаскивания. Из UIA читается только frame `TabView`
  (`ExplorerClient::tab_view_rect`), ширина полосы = `tab_view.w - 140 DIP*scale`,
  чтобы нативные кнопки окна оставались открытыми. Раскладка `plan_strip` чистая:
  естественная ширина вкладки зависит от длины подписи (104–208 DIP), при нехватке
  места вкладки сжимаются до 84 DIP с многоточием; при большем числе включается
  компактный overflow-режим (96–132 DIP), «+» закрепляется справа, появляются
  кнопки-шевроны ‹ ›, прокрутка работает колесом и кнопками, активная вкладка
  автоматически подкручивается в видимую область. При обычном числе вкладок «+»
  стоит сразу после последней. Рендер — Direct2D/DirectWrite (программный render
  target, общие кисти с SetColor/SetOpacity): иконка вкладки — нативная жёлтая папка
  Windows из `SHGetStockIconInfo(SIID_FOLDER)` (16/32 px `HICON` → premultiplied BGRA
  → `ID2D1Bitmap`; для цветных вкладок — тонированная копия с сохранением светотени),
  close/plus/шевроны — Segoe Fluent Icons, алиас/заголовок, тинт активной вкладки,
  тонкие сепараторы.
  Фон окна — непрозрачный цвет нативного заголовка Explorer, снятый `PrintWindow`
  в полосе под кнопками minimize/maximize/close (`sample_titlebar_color`, DIP-точки
  у правого края); это устраняет шов, когда DWM backdrop маленького owned-попапа
  тонировался иначе, чем заголовок Explorer (акцент/обои/active state). Проба
  обновляется при смене темы; окно перерисовывается в этот цвет вместо прозрачного
  Clear. На время жизни оверлея владельцу выставляется
  `DWMWA_TRANSITIONS_FORCEDISABLED=1` (если он ещё не был включён кем-то другим;
  при удалении оверлея возвращается `0`): Windows мгновенно скрывает owned-попап
  при сворачивании и анимирует только нативный кадр Explorer, из-за чего нативная
  полоса вкладок мелькала в minimize/restore-анимации; с отключёнными переходами
  сворачивание/восстановление мгновенные и вспышки нет.
  Поток оверлея не блокируется на UIA: геометрия и действия (`activate`, `close`,
  `open_tab`, `refresh_index`) выполняются в короткоживущих потоках и приходят
  через `mpsc` (`OverlayEvent`); каждый `send` постит wake в скрытое окно
  `WxpTabOverlayWake`, поэтому ожидание прерывается сразу. Ожидание — высокоточный
  waitable timer (`CREATE_WAITABLE_TIMER_HIGH_RESOLUTION`) через
  `MsgWaitForMultipleObjects` с `QS_ALLINPUT`: поток спит до события и не опрашивает
  окна постоянно. Out-of-context `SetWinEventHook` для `EVENT_OBJECT_LOCATIONCHANGE`
  (move/resize), `EVENT_OBJECT_DESTROY/SHOW/HIDE`, `EVENT_SYSTEM_MINIMIZESTART/
  MINIMIZEEND`, `EVENT_OBJECT_CLOAKED/UNCLOAKED` и `EVENT_SYSTEM_FOREGROUND` (Z-order)
  с фильтром `OBJID_WINDOW`/`CHILDID_SELF` постит wake в `WxpTabOverlayWake`; окно
  wake проверяет raw handle по отслеживаемым целевым окнам, поэтому чужие глобальные
  WinEvent-ы не запускают полный `update()`, а изменение кэша вкладок
  (`TabCache::touch()`) постит wake в зарегистрированное окно потока оверлея, так что
  палитра/monitor/действия обновляют полосу без ожидания таймера. Свои сообщения
  мыши/клавиатуры/фокуса/меню/редактора тоже выставляют `wake` и запускают `update()`
  при необходимости (hover-анимации, клики, потеря фокуса редактором, закрытие меню).
  Страховочный опрос — раз в 1000 мс при наличии окон оверлея (2000 мс, пока окон
  нет): он ловит пропущенные WinEvent-ы, смену cloak/DPI и тему (у смены темы нет
  отдельного хука, задержка обнаружения до ~1 с, а без окон до ~2 с). Активный кадр
  анимации (`update()` вернул `busy`) — 8 мс (~120 Гц) только на время
  hover/layout-анимации и `MOTION_HOLD`; само движение приходит WinEvent-ами и
  обрабатывается сразу, без 1 мс опроса. Из UIA-геометрии один раз извлекаются `StripInsets`
  в DIP (отступы `TabView` от frame окна), после чего `tab_view` на каждом тике
  выводится из `GetWindowRect` — поэтому move/resize/maximize/unmaximize и смена DPI
  не ждут UIA и не накапливают ошибку ширины; при чистом движении раскладка не
  пересчитывается, при изменении размера — мгновенный reflow. Через 70 мс
  стабильности (и сразу при восстановлении после minimize) запрашивается свежая
  UIA-геометрия (fallback 5 с) для валидации инсетов; если XAML после maximize/
  restore вернул ширину из предыдущего состояния (inconsistent/implausible rect),
  ответ отбрасывается. Анимации
  экспоненциальные (`tau` 45 мс для раскладки/активной вкладки, 28 мс для hover):
  плавные границы вкладок, переезд «+», появление новой вкладки, crossfade активной
  подсветки/крестика, hover-фон и шевроны. Клик по вкладке оптимистично меняет
  активную в кэше (`set_active_tab`) и подсвечивает её сразу, UIA `activate` идёт в
  фоне с откатом через `refresh_index` при ошибке; крестик/средняя кнопка → `close`,
  «+» → `open_tab` (с приглушением на время ожидания), пустая полоса →
  `PostMessageW(окну, WM_NCLBUTTONDOWN, HTCAPTION)`, двойной клик по пустой
  полосе (`CS_DBLCLKS`) → `SC_MAXIMIZE`/`SC_RESTORE`. Правый клик (`WM_RBUTTONUP`/
  `WM_CONTEXTMENU`) открывает собственное Win11-меню на Direct2D/DirectWrite
  (`overlay_menu.rs` — чистые пункты/раскладка/позиционирование, `overlay_menu_view/`
  — popup-окно): `WS_POPUP` c `WS_EX_TOOLWINDOW|WS_EX_TOPMOST`, DWM
  `DWMWCP_ROUND`/`DWMSBT_TRANSIENTWINDOW`/`DwmExtendFrameIntoClientArea`, тёмная/
  светлая тема и акцент `DwmGetColorizationColor` как у палитры, Segoe UI Variable
  с fallback, программный D2D render target, скруглённая карточка с тонкой
  рамкой, hover-подсветка, сепараторы, галочка у текущего цвета и шеврон `›` у
  Color. Меню по вкладке: «Rename alias... / Reset alias (если задан) / Color ▸
  (None + 8 цветов, подменю справа с переворотом/зажимом в work area монитора) /
  Copy path», по пустой полосе/«+»/шевронам — «New tab». Сброс алиаса очищает его
  без изменения цвета, возвращая название каталога. Меню позиционируется по
  курсору и зажимается в work area монитора (масштаб по DPI монитора курсора);
  подменю — no-activate popup, закрывается при наведении на другой пункт.
  Обрабатываются hover/клики мыши, Esc/стрелки/Enter, потеря активации/фокуса
  (клик вне меню), закрытие при сворачивании/смещении/исчезновении окна Explorer
  или оверлея; после закрытия фокус возвращается Explorer. Действия переиспользуют
  `open_tab`, цвет меняется через `set_tab_color` с
  `persist_aliases`, путь копируется через `clipboard::copy_text`. Двойной клик
  по вкладке (или «Rename alias...») открывает inline-редактор алиаса: отдельный
  временный topmost tool-popup `WxpTabAliasEditor` (`WS_EX_TOOLWINDOW|
  WS_EX_TOPMOST`, D2D/DWrite, поле над вкладкой по `editor_rect` с учётом DPI),
  который на время редактирования забирает фокус (через `force_foreground`),
  принимает Unicode/Backspace/Enter/Esc, валидирует `validate_alias` и при
  сохранении вызывает `set_tab_alias`+`persist_aliases`; пустой ввод очищает
  алиас, невалидный не сохраняется (редактор остаётся открыт), потеря фокуса/
  закрытие окна отменяют правку. По завершении редактор уничтожается, фокус
  возвращается окну Explorer. Окна редактора/меню ищутся в `OverlayApp::windows`
  (ключ — raw целевого окна Explorer) по hwnd оверлея через
  `overlay_by_hwnd`/`overlay_by_hwnd_mut`, а не по ключу map. При наведении на вкладку с алиасом или обрезанным
  заголовком оверлей публикует в общий `OverlayHoverRegistry` (`Arc<Mutex<HashMap>>`,
  ключ — hwnd оверлея) её полный заголовок и экранные границы (по высоте вкладки);
  hover-тултип читает этот снимок. После прокрутки колёсами/шевронами hover
  пересчитывается по целевой раскладке, чтобы подсветка не оставалась на уехавшей
  вкладке. При сворачивании/скрытии окна оверлей скрывается и очищает запись,
  при восстановлении сразу показывается из кэша без fade-задержки и запрашивает
  свежую геометрию. Не реализовано в прототипе: accessibility-слой (фаза 6);
  многомониторный/высокий DPI live не проверялся.
* Hover-тултип (`alias_tooltip.rs`): отдельный поток `wxp-alias-tip` с насосом
  сообщений раз в 120 мс проверяет `GetCursorPos`/`WindowFromPoint` (дешёвые Win32
  вызовы). Если корень под курсором — `WxpTabOverlay`, поток берёт запись из
  `OverlayHoverRegistry` (алиас или обрезанный заголовок) и показывает полный текст
  без UIA-запросов; если это `CabinetWClass` вне оверлея — прежний fallback: при
  неподвижности ≥350 мс в верхней полосе (90 DIP) и наличии алиасов делает
  `refresh_index` и `tab_bounds` (UIA), находит вкладку и показывает алиас. Окно
  подсказки — маленький topmost no-activate popup (`WxpAliasTip`,
  `WM_NCCALCSIZE=0`, DWM rounded corners, GDI-текст Segoe UI Variable,
  тёмная/светлая тема). Классический `tooltips_class32` без манифеста ComCtl32 v6 в
  этом бинаре ANSI-only (`TTM_ADDTOOLW` возвращает 0), поэтому используется
  собственное окно. Курсор вне вкладки/палитра открыта/поток останавливается —
  тултип скрывается.
* Свёрнутое окно Explorer перед UIA-действиями (`activate`/`close`) временно
  восстанавливается `SW_SHOWNOACTIVATE` в `wxp-explorer::win32`, чтобы палитра
  могла переключиться на вкладку или закрыть её, не теряя фокус.
* Иконка приложения — логотип из `assets/icon.ico`, встроенный в `wxp-desktop` и
  `wxp` через `build.rs`/`tauri-winres`: используется треем, иконками классов окон
  (включая трей, настройки, палитру, диалоги и оверлей), заголовком окна настроек
  (Direct2D-битмап из того же ресурса) и README (`assets/logo.png`). Ограничения
  оверлей-прототипа перечислены выше и в `roadmap.md` (5.4).

---

## 9. UI-контракт (на будущее)

UI не вызывает COM и не знает про `windows`. Он работает с фасадом:

```rust
pub struct Engine { /* ... */ }

impl Engine {
    pub fn snapshot(&self) -> Result<SessionSnapshot>;
    pub fn restore_last(&self) -> Result<RestoreReport>;
    pub fn presets(&self) -> Result<Vec<PresetMeta>>;
    pub fn restore_preset(&self, id: Uuid) -> Result<RestoreReport>;
    pub fn subscribe(&self) -> Receiver<EngineEvent>;
}

pub enum EngineEvent {
    SessionChanged(SessionSnapshot),
    RestoreProgress { window: usize, tab: usize, total_tabs: usize },
    RestoreFinished(RestoreReport),
    ExplorerRestarted,
    Error(EngineError),
}
```

Правила:

* движок живёт на своём потоке, UI — на главном (STA);
* UI получает события и рисует; никаких блокирующих вызовов в обработчике события;
* «долгие» операции (restore) — через движок, прогресс — событиями;
* UI-стек выбран в фазе 4: нативный Win32 + Direct2D/DirectWrite (без Slint);
  live-алиасы реализованы в desktop (фаза 5), контракт движка остаётся заделом
  для оверлея.

---

## 10. Ошибки и логи

* `core`: `thiserror`, доменные enum'ы, без `anyhow`.
* `explorer`: `ExplorerError` хранит `HResult`, операцию, `hwnd`, `tab_index`. В UI отдаём человеческий текст, HRESULT — в лог.
* `store`: `StoreError { Io, Serde, SchemaTooNew, Corrupt }`.
* `cli`/`desktop`: `anyhow` только на верхнем уровне.
* `update`: `anyhow` с контекстом на каждой операции (URL, HTTP-статус, файл, checksum); `unsafe` только в `http.rs` с `// SAFETY:`.
* Логи: `tracing` + `tracing-subscriber`, JSON-опционально; поля `op`, `hwnd`, `index`, `location`, `ms`.
* Ротация: файл 5 МиБ; ротация в `.<NNN>`-части, храним последние 7 файлов на префикс.
* Паника: hook в `wxp-logging` пишет `tracing::error!` (сообщение, место, поток, backtrace при `RUST_BACKTRACE`) синхронно в лог, затем вызывает прежний hook; при `panic = "abort"` процесс завершается без восстановления состояния.

---

## 11. Тестирование

| Уровень | Что | Как |
|---|---|---|
| unit (core) | `Location::parse`, инварианты, `plan()`, `reconcile()` | таблицы кейсов, без ОС |
| unit (store) | атомарная запись, чтение битого файла, миграции | `tempfile` |
| unit (explorer) | классификация путей, маппинг HRESULT | без Explorer |
| unit (update) | версии, разбор релиза и выбор ассетов, `SHA256SUMS.txt`, URL, env-overrides | таблицы кейсов, `tempfile`, без сети |
| integration | capture → restore на временном окне | фича `integration`, `#[ignore]`, всегда закрывает своё окно |
| smoke | `wxp doctor` на живой системе | ручной/CI на self-hosted |

Правила интеграционных тестов:

* никогда не трогаем окна пользователя;
* создаём своё окно `explorer.exe /n,C:\Windows`, работаем только с ним по HWND;
* в конце — `WM_CLOSE` + проверка, что окно исчезло;
* таймауты теста — 30 с.

Фейки для core-тестов: `FakeExplorer` (Vec), `MemoryStore` (HashMap).

---

## 12. Конвенции и линты

* edition 2024, MSRV 1.85 (локально 1.97).
* `#![forbid(unsafe_code)]` в `core` и `store`.
* `clippy.toml`: `disallowed-methods = ["std::process::exit"]`, `disallowed-types = ["std::sync::Mutex"]`? Нет — мьютексы нужны; ограничимся `unwrap_used`/`expect_used` через `#![deny]` в либах.
* `rustfmt.toml`: `max_width = 100`, `imports_granularity = "Module"` (nightly-опция — не включаем; используем stable).
* Имена: `snake_case` модули, `PascalCase` типы, глаголы в методах (`capture`, `restore`, `plan`).
* Публичный API крейта — только через `lib.rs` (`pub use`), внутреннее — `pub(crate)`.
* Один PR = одна фаза/подфаза; сообщения — Conventional Commits (`feat(core): ...`).

---

## 13. Анти-цели (что не делаем)

* Никакого инжекта, патчинга `explorer.exe`, правки системного реестра «для красоты».
* Никакого `tokio`/async: всё синхронно, событийно, на потоках.
* Никаких «утилит» (`utils.rs`) — только модули с ответственностью.
* Никаких трейтов «на будущее» (Clock, Logger, Config).
* Никакого UI-кода в `core` и никаких `windows`-типов в домене.
* Никаких фиксированных `sleep` в рабочем коде (только `wait_for` с таймаутом).
* Никакого хранения состояния в глобалах, кроме неизменяемых путей (`OnceLock`).

---

## 14. Зафиксированные решения (ADR-стиль)

| # | Решение | Альтернатива | Почему |
|---|---|---|---|
| 1 | Компаньон поверх Explorer | инжект / замена | риск и сроки; публичные API достаточны |
| 2 | `IShellWindows` для чтения + UIA для действий | только UIA | UIA-запрос по окну ~2 с, COM — 2–20 мс |
| 3 | JSON-файлы на сущность | SQLite | объёмы единицы, проще бэкап и диффы |
| 4 | Один MTA-worker для UIA | вызовы с UI-потока | не подвешивать интерфейс, кеш в одном месте |
| 5 | Без async runtime | tokio | нет сетевых/параллельных задач, только блокирующие вызовы |
| 6 | CLI-first, UI позже | сразу UI | ядро проверяется без UI, меньше мусора |
| 7 | `Location` как enum + `Raw` | только String | типизация + forward-compat |
| 8 | Планировщик отдельно от исполнителя | всё в одном | тестируемость и предсказуемость |
| 9 | Модель `Settings` в `core`, чтение/запись в `store` через `SettingsStore` | держать настройки в `store` | единый контракт для core-сервисов, export/import и будущих настроек (язык, правила алиасов) |
| 10 | `LabelService` и `reconcile_live_labels` в `core` | логика меток в desktop | один код для CLI/desktop, тестируемость без ОС, база для правил алиасов |
| 11 | `app/` в desktop разбит по ответственности | один `app.rs` | новые UI-фичи не раздувают один файл и не конфликтуют по коду |
