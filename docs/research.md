# WinExplorer+ — исследование: вкладки, пресеты и переименование в Windows 11

Дата: 2026-12-13
Целевая ОС: Windows 11 (проверено на 26200.10251, 25H2, x64)

---

## 0. TL;DR

**Это возможно.** Но с одной важной оговоркой:

| Хочу | Возможно? | Как |
|---|---|---|
| Читать список вкладок Explorer (все окна, порядок, пути) | ✅ да | `IShellWindows` + UI Automation |
| Сохранять сессию / пресеты (workspaces) | ✅ да | свой JSON/SQLite + COM |
| Восстанавливать окна и вкладки | ✅ да | `AddButton` (UIA) + `Navigate2` (COM) |
| Переключать / закрывать / создавать вкладки | ✅ да | UIA patterns |
| Переименовывать вкладку **внутри самого Explorer** | ⚠️ нет публичного API | только alias-слой, оверлей или инжект в `explorer.exe` |
| Менять порядок вкладок перетаскиванием | ⚠️ нет API | только эмуляция мыши (хрупко) |
| Свой дизайн панели вкладок | ⚠️ только оверлеем | отдельное окно поверх таба |
| Не жрать память | ✅ да | нативный Rust без WebView2/.NET |

**Рекомендация:** делать «компаньон» поверх Explorer (вариант A), без инжекта и без патчинга системных файлов.
Переименование — через alias-слой (палитра, дашборд, позже оверлей), плюс опционально «настоящее» переименование через junction-папки.
Полноценная замена Explorer (вариант B) — возможна, но это отдельный продукт на 6–12 месяцев.

---

## 1. Что именно проверено на этой машине (эмпирика)

Все выводы ниже — не теория, а замеры на живом `explorer.exe` (build 26200.10251).

### 1.1. Как устроены вкладки Explorer в 25H2

В процессе `explorer.exe` загружены:

```
Microsoft.UI.Xaml.dll            (WindowsAppRuntime.CBS 2.8)
Microsoft.UI.Xaml.Controls.dll
WinUICohabitation.dll
Windows.UI.FileExplorer.dll
explorerframe.dll, twinui.pcshell.dll, dcompi.dll
```

То есть **панель вкладок — это WinUI 3 (XAML) `TabView`**, а не старый DirectUI. Для нас это плюс: XAML отдаёт полноценное дерево UI Automation.

Фактическое дерево UIA (окно класса `CabinetWClass`):

```
Tab          class=Microsoft.UI.Xaml.Controls.TabView   AutomationId=TabView
  TabItem    class=ListViewItem      Name="Загрузки"     (без AutomationId)
    Button   AutomationId=CloseButton   Name="Закрыть вкладку"
  TabItem    class=ListViewItem      Name="Этот компьютер"
    Button   AutomationId=CloseButton
Button       AutomationId=AddButton   Name="Добавить новую вкладку"
Button       AutomationId=CloseButton Name="Закрыть вкладку"   (у активной вкладки)
```

Важные детали:

* `TabItem.Name` = отображаемое имя папки (локализованное). `AutomationId` у вкладок пустой.
* Кнопка закрытия есть **у каждой** вкладки (16 вкладок → 16 кнопок `CloseButton`), а не только у активной.
* Все вкладки присутствуют в UIA, даже если они прокручены за пределы полосы: у невидимых `BoundingRectangle = Empty`, но `Name` читается.
* `TabView` **не поддерживает** `ScrollPattern`.
* `SelectionItemPattern.Select()` реально переключает вкладку; `TabItem.IsSelected` отражает выбор.
* Класс окна — `CabinetWClass`, как и в старых версиях.

### 1.2. `IShellWindows` — «второй, быстрый» источник правды

Каждая вкладка = отдельный `ShellBrowser` в коллекции `ShellWindows`, но `HWND` у них **общий** (верхнеуровневое окно):

```
ShellWindows count = 16 (для одного окна с 16 вкладками)
  [0] hwnd=1967716 loc='Windows'        url='file:///C:/Windows'
  [1] hwnd=1967716 loc='Пользователи'   url='file:///C:/Users'
  ...
```

Порядок элементов совпал с порядком вкладок в UIA. Это критично: **сессию можно снимать без UIA**, за 2–20 мс, а UIA использовать только для операций.

Для виртуальных папок `LocationURL` пустой, но `Document.Folder.Self.Path` даёт канонический путь, который можно восстановить:

| Вкладка | `LocationURL` | `Document.Folder.Self.Path` |
|---|---|---|
| `C:\Windows` | `file:///C:/Windows` | `C:\Windows` |
| Этот компьютер | *(пусто)* | `::{20D04FE0-3AEA-1069-A2D8-08002B30309D}` |
| Корзина | *(пусто)* | `::{645FF040-5081-101B-9F08-00AA002F954E}` |
| Сеть | *(пусто)* | `::{F02C1A0D-BE21-4350-88B0-7367FC96EF3C}` |
| Главная (Home) | *(пусто)* | `::{F874310E-B6B7-47DC-BC84-B9E6B38F5903}` |

`Navigate2("::{CLSID}")` и `Navigate2("shell:Downloads")` работают — значит восстанавливать можно не только файловые пути, но и «Этот компьютер», «Корзину», «Главную».

### 1.3. Замеры производительности

| Операция | Время (PowerShell, COM/UIA) |
|---|---|
| `ShellWindows` enumeration (2 окна) | 2–23 мс |
| Полный `FindAll(Descendants)` по окну | **~2000 мс** ❌ |
| `FindAll(TabItem)` внутри уже найденного `TabView` | 1–17 мс ✅ |
| Поиск `TabView` обходом `TreeScope.Children` (BFS) | ~170 мс (один раз на окно) |
| `AddButton.Invoke()` → появление нового ShellBrowser | ~400 мс |
| `Navigate2(path)` → загрузка | ~180 мс |
| Восстановление 6 вкладок «в лоб» | 3.6 с (~600 мс/вкладка) |
| `SetWindowPos` на окно Explorer | работает, размер применяется |

Вывод: **нельзя делать `FindAll` от окна** — это 2 секунды. Нужно один раз найти `TabView` (BFS по `Children`, ~170 мс), закешировать его и дальше работать только с его поддеревом (1–17 мс). В Rust с `uiautomation` будет быстрее, но архитектурно закладываемся на кеш.

Восстановление ~0.5 с/вкладка — это цена, которую платит сам Explorer при создании shell browser. Ускорить можно конвейером: сначала пачкой создать вкладки, потом параллельно навигировать.

### 1.4. Чего в API нет

* Нет `Rename` у вкладки: `Name` в UIA read-only, `ValuePattern` отсутствует.
* Нет `Reorder`/`Move`: drag&drop вкладок не автоматизируется через UIA.
* Нет события «вкладка создана/закрыта» на уровне COM. Есть UIA events и `SetWinEventHook`.
* Нет способа получить «свою» панель вкладок без оверлея/инжекта.

### 1.5. Нативная опция Windows

Восстановление окон при входе регулируется `HKCU\...\Explorer\Advanced\PersistBrowsers` (Folder Options → «Восстанавливать прежние окна папок при входе»). **Сейчас у тебя значение не задано (выключено)** — вероятно, поэтому вкладки и не переживают перезагрузку. Даже если включить, это даст только «как было», без имён, пресетов и управления.

---

## 2. Варианты решения

### A. Компаньон поверх Explorer (рекомендуется)

Отдельный процесс на Rust. Не трогает `explorer.exe`, не инжектит DLL, не требует админа.
Общается с Explorer через два публичных канала: `IShellWindows`/`IWebBrowser2` (COM) и UI Automation.

**Даёт:**
* автоснимок сессии (все окна + вкладки + порядок + активная вкладка + позиции окон);
* именованные workspace-пресеты, восстановление в фоне;
* палитра команд по хоткею: поиск по всем открытым вкладкам, переход, закрытие;
* alias-имена вкладок (в палитре/дашборде; позже — оверлеем);
* авто-восстановление после ребута/креша;
* tray, jump list, автозапуск.

**Не даёт:** изменить подпись вкладки в самой полосе Explorer (без оверлея/инжекта).

**Риски:** средние. Зависимость от WinUI-разметки (классы/AutomationId) может меняться между сборками → нужен fallback (горячие клавиши Ctrl+T/Ctrl+W/Ctrl+Tab через `SendInput`) и feature-detection.

**Память:** 10–40 МБ в зависимости от UI-стека.
**Трудозатраты:** MVP 1–2 недели, продуктовая версия 4–6 недель.

---

### B. Свой файловый менеджер (замена Explorer)

Rust-приложение, которое **само** рисует вкладки, сайдбар, пресеты — и хостит настоящий shell-view через `IExplorerBrowser` (`CLSID_ExplorerBrowser`), чтобы не переписывать файловые операции.

**Даёт:** полный контроль: переименование вкладок, порядок, цвета, workspace, свои панели, «нативный» вид файлов.
**Не даёт:** ничего бесплатно — контекстные меню, drag&drop, thumbnails, поиск, навигация, буфер обмена и т.д. придётся допиливать.
**Риски:** низкие технически (публичный COM), высокие продуктово (объём работы, баги).
**Память:** 60–120 МБ (shell-view в нашем процессе + UI).
**Трудозатраты:** 6–12 месяцев до уровня «не хуже Explorer».

Разумно как **эволюция** проекта: сначала компаньон, потом (если захочется) своё окно с `IExplorerBrowser` и нашими вкладками.

---

### C. Инжект DLL в `explorer.exe`

DLL внедряется в процесс Explorer и через `Microsoft.UI.Xaml` меняет `TabViewItem.Header`, прячет родную полосу, добавляет свою.

**Даёт:** настоящее переименование в родной полосе, полный контроль над UI вкладок.
**Риски:** очень высокие:
* привязка к внутренним символам/паттернам WinUI (ломается с каждым обновлением Windows);

* эвристики антивирусов на «injection into explorer.exe» (ложные срабатывания, блокировки);
* отладка и поддержка — постоянная.

**Трудозатраты:** 2–4 недели на прототип, потом вечная поддержка.
**Вывод:** не для v1. Можно оставить экспериментальной веткой.

---

### D. Контейнер вкладок (как Groupy)

Наше окно «забирает» окна Explorer через `SetParent` и показывает их как вкладки. Переименование — наше, полное.

**Даёт:** любые подписи, порядок, группы; работает и с другими приложениями.
**Риски:** reparenting ломает DWM-анимации, тени, snap layouts, иногда ввод; внутри каждой вкладки остаётся родная полоса вкладок Explorer (двойные вкладки); фокус/активация — боль.
**Память:** низкая (своё окно).
**Трудозатраты:** 3–6 недель до «терпимо».
**Вывод:** технически интересно, но UX хуже, чем у A.

---

### E. Тонкий лаунчер + junction-алиасы

Минимум UI: хоткей/трей + JSON-пресеты + «настоящие» имена через junction-папки.

Идея: создаём `%LOCALAPPDATA%\WinExplorer+\aliases\<Имя>` как junction на реальную папку и открываем в вкладке его. Explorer показывает имя junction'а — то есть **настоящее переименование без инжекта**, но ценой реальной записи на диск и «кривого» пути в адресной строке.

**Даёт:** переименование, которое переживает перезапуск и видно везде.
**Ограничения:** только локальные NTFS-папки, мусор в файловой системе, не работает для виртуальных папок.
**Вывод:** не основной механизм, но хорошая **опциональная фича** для «закреплённых» рабочих папок.

---

### Сводная таблица

| | A. Компаньон | B. Свой менеджер | C. Инжект | D. Контейнер | E. Junction |
|---|---|---|---|---|---|
| Сохранение сессии | ✅ | ✅ | ✅ | ✅ | ✅ |
| Пресеты/workspaces | ✅ | ✅ | ✅ | ✅ | ✅ |
| Переименование в UI Explorer | ❌ (алиас/оверлей) | ✅ | ✅ | ✅ (своя полоса) | ✅ (реально) |
| Свой дизайн вкладок | ⚠️ оверлей | ✅ | ✅ | ✅ | ❌ |
| Риск для системы | низкий | низкий | **высокий** | средний | низкий |
| Память | 10–40 МБ | 60–120 МБ | 10–30 МБ | 15–30 МБ | <10 МБ |
| Срок до MVP | 1–2 нед | 6–12 мес | 2–4 нед | 3–6 нед | 2–3 дня |
| Ломается с обновлениями | редко | нет | **часто** | иногда | нет |

---

## 3. Рекомендуемая архитектура (вариант A)

### 3.1. Процесс и потоки

```
┌─────────────────────────────────────────────────────────┐
│ win-explorer-plus.exe                                   │
│                                                         │
│  Main thread (STA, OleInitialize)                       │
│   ├─ tray icon / hotkey (RegisterHotKey)                │
│   ├─ UI: палитра + дашборд (Slint или D2D)              │
│   └─ окно-оверлей (позже)                               │
│                                                         │
│  Worker thread (MTA, CoInitializeEx)                    │
│   ├─ IUIAutomation (кеш TabView по HWND)                │
│   ├─ IShellWindows снапшоты                             │
│   └─ очередь команд: snapshot/restore/select/close/new  │
│                                                         │
│  Watcher thread                                         │
│   └─ SetWinEventHook: create/destroy/move/foreground    │
│      + ожидание смерти процесса explorer.exe            │
└─────────────────────────────────────────────────────────┘
```

Почему так:
* UI Automation нельзя дёргать с UI-потока — зависнет палитра.
* `IUIAutomation` живёт в MTA-потоке, команды — через `mpsc`, результаты — через канал обратно.
* Один watcher на `SetWinEventHook(WINEVENT_OUTOFCONTEXT)` — почти нулевой CPU.

### 3.2. Слои

```
core/
  explorer/        окна и вкладки: enum, snapshot, restore, select, close, new
    shell_windows.rs   IShellWindows + IWebBrowser2 (быстро, канонические пути)
    uia.rs             TabView: AddButton, CloseButton, TabItem, SelectionItem
    locate.rs          BFS-поиск TabView по HWND + кеш
  session/         модель Session/Workspace, JSON, атомарная запись
  alias/           alias-имена, привязка к (workspace, index) и к живым вкладкам
  watch/           WinEventHook, ре-аттач после рестарта Explorer
  ui/              палитра, дашборд, трей
  platform/        Win32: DWM/Mica, DPI, hotkey, autostart, single instance
```

### 3.3. Модель данных

```rust
struct Workspace {
    id: Uuid,
    name: String,
    created_at: i64,
    windows: Vec<WindowState>,
}

struct WindowState {
    rect: Option<Rect>,          // физические пиксели
    monitor: Option<String>,     // device id, чтобы вернуть на тот же монитор
    active_tab: usize,
    tabs: Vec<TabState>,
}

struct TabState {
    location: String,            // "C:\..." | "::{CLSID}" | "shell:..."
    alias: Option<String>,       // наше имя
}
```

Хранение: `%APPDATA%\WinExplorer+\workspaces.json`, `session.json`, `settings.json`.
Запись — temp + `MoveFileEx(REPLACE_EXISTING)`; при старте — fallback на `.bak`.

### 3.4. Снятие сессии

1. `IShellWindows::get_Count`, для каждого элемента — `IWebBrowser2`.
2. Сгруппировать по `HWND`, порядок сохранить как есть (совпадает с порядком вкладок).
3. Для каждой вкладки: `Document.Folder.Self.Path` (канонический путь), `LocationName` (для отображения), `LocationURL`.
4. Активная вкладка: `TabItem.IsSelected` из UIA (fallback — сравнение с заголовком окна).
5. `GetWindowRect` + монитор.
6. Дебаунс 300–500 мс после изменения, запись в `session.json` (ring buffer последних N сессий).

Стоимость: 2–20 мс на окно. Можно снимать хоть каждую секунду.

### 3.5. Восстановление

1. Пользователь выбирает workspace (или «последняя сессия»).
2. Для каждого окна:
   * открыть новое окно: `ShellExecuteEx("explorer.exe", "/n,C:\\")` (нейтральный путь);
   * дождаться нового `CabinetWClass` (WinEvent или опрос 20 мс);
   * `SetWindowPos` в сохранённый rect (без активации);
   * вкладка №0: `Navigate2(location)`;
   * вкладки №1..N: `AddButton.Invoke()` → дождаться нового ShellBrowser → `Navigate2(location)`;
   * `Select(active_tab)`.
3. Окна восстанавливать параллельно (по потоку на окно), вкладки — конвейером.
4. Показывать прогресс в палитре/трее, не красть фокус.

Ожидаемая скорость: ~0.5 с на вкладку, 10 вкладок ≈ 4–6 с. Это ограничение Explorer, не наше.

### 3.6. Alias-имена (переименование)

* Alias хранится в workspace и в live-сессии.
* Показывается в палитре, дашборде, поиске, тултипах.
* Живые вкладки: ключ `(hwnd, tab_index)` + периодическая реконсиляция по `location` при изменении состава.
* В Explorer'e подпись не меняется — это честно написано в UI («display name»).
* Позже: оверлей-полоса (см. 3.7), которая рисует наши имена поверх родных.

### 3.7. Оверлей-полоса (фаза 3)

Технически:

* отдельное окно `WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`, **owner = HWND окна Explorer**;
* позиция = `BoundingRectangle` элемента `TabView` (проверено: `422,285,1162,38` при окне `414,283`);
* перерисовка на `EVENT_OBJECT_LOCATIONCHANGE` + изменения состава вкладок;
* клик → `SelectionItemPattern.Select()` + `SetForegroundWindow(owner)`;
* средний клик → `CloseButton` этой вкладки; «+» → `AddButton`;
* своя прокрутка, свои анимации, свои тултипы;
* Mica Alt через `DwmSetWindowAttribute(DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_TABBEDWINDOW)`.

Риски: пиксель-перфект по фону и анимациям, доступность (нужен свой UIA-провайдер), конфликт с родным hover/scroll. Поэтому — только после того, как ядро стабильно. Альтернатива на старте: не оверлей, а «чипы» с alias в палитре.

### 3.8. Что в MVP

**M0 (спайк, 1–2 дня)**
- [x] подтвердить UIA-доступ (сделано)
- [x] подтвердить `Navigate2` (сделано)
- [x] подтвердить `AddButton`/`CloseButton`/`Select` (сделано)
- [ ] прототип на Rust: enum + save + restore одного окна

**M1**
- трей, single instance, автозапуск
- глобальный хоткей → палитра всех вкладок (поиск, переход)
- «Сохранить сессию» / «Восстановить последнюю»
- автоснимок + восстановление после рестарта

**M2**
- workspace'ы: CRUD, список в трее, jump list
- alias-имена, редактор
- восстановление позиций окон и мониторов
- настройки (JSON + UI)

**M3**
- оверлей-полоса с переименованием
- drag-reorder (эмуляция мыши, опционально)
- junction-алиасы для «настоящих» имён

**M4 (эксперимент)**
- инжект, если очень захочется нативного rename
- свой shell на `IExplorerBrowser`

---

## 4. Зависимости

### 4.1. Ядро (обязательно)

| Крейт | Версия | Зачем |
|---|---|---|
| `windows` | 0.101 | Win32, COM, DWM, D2D/DWrite, hooks |
| `uiautomation` | 0.26 | обёртка `IUIAutomation` (зависит от `windows 0.101` — версии совпадают) |
| `serde` + `serde_json` | 1.0 / 1.0 | пресеты и настройки |
| `anyhow` + `thiserror` | 1 / 2 | ошибки |
| `tracing` + `tracing-subscriber` | 0.1 / 0.3 | логи (файл + ring buffer) |
| `directories` | 6 | `%APPDATA%` |
| `uuid` | 1 | id workspace'ов |

Фичи `windows` (целевой набор):

```toml
windows = { version = "0.101", features = [
  "Win32_Foundation",
  "Win32_System_Com", "Win32_System_Ole", "Win32_System_Variant",
  "Win32_System_Threading", "Win32_System_LibraryLoader",
  "Win32_System_Registry", "Win32_System_SystemInformation",
  "Win32_UI_WindowsAndMessaging", "Win32_UI_Accessibility",
  "Win32_UI_Shell", "Win32_UI_HiDpi", "Win32_UI_Input_KeyboardAndMouse",
  "Win32_Graphics_Dwm", "Win32_Graphics_Gdi",
  "Win32_Graphics_Direct2D", "Win32_Graphics_DirectWrite",
  "Win32_Storage_FileSystem",
] }
```

### 4.2. UI — три варианта

| Вариант | Память (оценка) | Бинарь | Скорость разработки | Win11-вид | Комментарий |
|---|---|---|---|---|---|
| **Slint 1.19** | 30–50 МБ | 6–12 МБ | быстро | хороший, кастомная тема | декларативный UI, GPU/software рендер; Mica — через прозрачное окно + DWM (нужен спайк) |
| **egui 0.38 / eframe** | 45–80 МБ | 8–15 МБ | очень быстро | средний, надо темизировать | проще всего списки/палитра/IME; прозрачность и Mica из коробки |
| **Нативный Win32 + D2D/DWrite** | 8–20 МБ | 2–4 МБ | медленно | максимальный | полный контроль, Mica «как у проводника», но всё рисовать самому (включая IME и скролл) |
| Tauri 2.13 (для сравнения) | 120–250 МБ | 15–30 МБ | быстро | хороший | WebView2 — против цели «не жрать память» |

**Моя рекомендация:** начать со **Slint** (быстро получить нормальный UI), оверлей и трей — нативно. Если по замерам память/старт не устроят — палитру переписать на D2D, она маленькая.

### 4.3. Опционально

| Крейт | Версия | Зачем | Альтернатива |
|---|---|---|---|
| `tray-icon` | 0.28 | трей | `Shell_NotifyIconW` вручную (~100 строк) |
| `global-hotkey` | 0.11 | хоткей | `RegisterHotKey` (~30 строк) |
| `rusqlite` (bundled) | 0.44 | история сессий | JSON + ring buffer |
| `arboard` | 3.7 | копировать пути | Win32 clipboard |
| `windows-registry` | 0.101 | автозапуск | `winreg` 0.56 / Win32 API |
| `single-instance` | 0.3 | один экземпляр | `CreateMutexW` |

> `tray-icon`/`global-hotkey` тянут `windows-sys` 0.59–0.61 — второй набор биндингов. Для «супероптимизации» проще написать трей и хоткей на `windows`, чтобы остался один `windows 0.101`.

### 4.4. `Cargo.toml` (черновик)

```toml
[package]
name = "win-explorer-plus"
version = "0.1.0"
edition = "2024"
rust-version = "1.85"

[dependencies]
windows = { version = "0.101", features = [ /* см. 4.1 */ ] }
uiautomation = "0.26"
serde = { version = "1", features = ["derive"] }
serde_json = "1"
anyhow = "1"
thiserror = "2"
tracing = "0.1"
tracing-subscriber = { version = "0.3", features = ["env-filter"] }
directories = "6"
uuid = { version = "1", features = ["v4", "serde"] }
slint = { version = "1.19", default-features = false, features = [
  "backend-winit", "renderer-femtovg",
] }

[build-dependencies]
slint-build = "1.19"
embed-resource = "3"   # манифест, иконка, версия

[profile.release]
opt-level = "s"
lto = "fat"
codegen-units = 1
panic = "abort"
strip = true
```

Манифест приложения (`app.manifest`):

```xml
<assembly ...>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
      <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
      <activeCodePage xmlns="http://schemas.microsoft.com/SMI/2019/WindowsSettings">UTF-8</activeCodePage>
    </windowsSettings>
  </application>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/> <!-- Win10/11 -->
    </application>
  </compatibility>
</assembly>
```

### 4.5. Что НЕ берем

* Electron/WebView2/Tauri — память.
* .NET/WinUI 3 — не Rust, тяжёлый рантайм.
* Инжект-библиотеки (MinHook/Detours) — только если пойдём в вариант C.
* `tokio` — не нужен: всё событийное, потоков хватает.

---

## 5. Интеграция в дизайн Windows 11

| Что | Как |
|---|---|
| Mica / Mica Alt | `DwmSetWindowAttribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE /*38*/, DWMSBT_MAINWINDOW /*2*/ или DWMSBT_TABBEDWINDOW /*4*/)` + `DwmExtendFrameIntoClientArea(-1)` + обработка `WM_NCCALCSIZE`/`WM_ERASEBKGND` |
| Скругления | `DWMWA_WINDOW_CORNER_PREFERENCE /*33*/ = DWMWCP_ROUND /*2*/` |
| Тёмная тема | `DWMWA_USE_IMMERSIVE_DARK_MODE /*20*/` по `AppsUseLightTheme` |
| Рамка/заголовок | `DWMWA_BORDER_COLOR /*34*/`, `DWMWA_CAPTION_COLOR /*35*/`, `DWMWA_TEXT_COLOR /*36*/` |
| Шрифт | Segoe UI Variable Text/Display (в Slint — `@font-face` или системный) |
| Радиусы/отступы | 4/8 px, контролы 32 px, list item 40 px — как в WinUI |
| Акцент | `DwmGetColorizationColor` / `UISettings.GetColorValue(Accent)` |
| Анимации | 120–200 мс, ease-out; учитывать `SPI_GETCLIENTAREAANIMATION` |
| Тени | `DWMWA_NCRENDERING_POLICY = DWMNCRP_DISABLED` для оверлея |
| DPI | PerMonitorV2, пересчёт на `WM_DPICHANGED`; координаты UIA — физические пиксели |
| Трей | `Shell_NotifyIconW` + меню как у Win11 (rounded, Mica) |

Точные константы DWM: `DWMWA_SYSTEMBACKDROP_TYPE = 38`, `DWMSBT_MAINWINDOW = 2`, `DWMSBT_TRANSIENTWINDOW = 3`, `DWMSBT_TABBEDWINDOW = 4` (Windows 11 22621+).

---

## 6. Бюджет производительности

| Метрика | Цель | Как достигаем |
|---|---|---|
| Холодный старт | < 200 мс | без рантаймов, ленивая инициализация UIA |
| Idle RAM | 10–40 МБ | нативный UI или Slint; без WebView |
| Idle CPU | ~0% | события, а не polling; debounce |
| Снимок сессии (20 вкладок) | < 50 мс | `IShellWindows`, без UIA |
| Восстановление 10 вкладок | 4–6 с | конвейер, параллельные окна, прогресс |
| Реакция палитры | < 50 мс | кеш списка вкладок, поиск в памяти |
| Бинарь | 3–10 МБ | `lto=fat`, `strip`, `opt-level=s` |

Приёмы:
* кеш `TabView`-элемента на HWND; инвалидация по `StructureChanged`/`WinEvent`;
* никаких `FindAll(Descendants)` от окна;
* `IShellWindows` для чтения, UIA только для действий;
* один MTA-поток для UIA, команды через канал;
* debounce 300–500 мс на события;
* отложенная загрузка UI (палитра создаётся при первом вызове, дашборд — по требованию);
* `SetProcessWorkingSetSize`/`EmptyWorkingSet` — не использовать, это вредно.

---

## 7. Риски и mitigation

| Риск | Вероятность | Что делаем |
|---|---|---|
| WinUI-разметка изменится в новой сборке Windows | средняя | feature-detection по `ClassName`/`ControlType`, а не по `AutomationId`; fallback на `SendInput` (Ctrl+T/W/Tab) |
| UIA тормозит / подвешивает | средняя | кеш, scoped-запросы, таймауты, отдельный поток, watchdog |
| Порядок вкладок после ручного drag не совпадает с `ShellWindows` | средняя | сверять x-координаты из UIA, хранить порядок по rect |
| Explorer перезапустился | высокая | WinEventHook + ожидание процесса, полный re-attach, восстановление оверлея |
| Окно Explorer запущено от админа | низкая | UIA может быть ограничен — показываем «недоступно» |
| Своя нативная опция восстановления конфликтует | средняя | определяем `PersistBrowsers`, при восстановлении закрываем дубли |
| Антивирус на инжект | — | в варианте A инжекта нет |
| Локализация | высокая | никогда не сравниваем локализованные строки; используем CLSID/пути/id |
| Много мониторов / смешанный DPI | средняя | PerMonitorV2, храним монитор + физические координаты |

---

## 8. Проверенные рецепты (для реализации)

### 8.1. Список вкладок (COM, быстро)

```rust
let shell_windows: IShellWindows =
    CoCreateInstance(&CLSID_ShellWindows, None, CLSCTX_ALL)?;

for i in 0..shell_windows.Count()? {
    let disp: IDispatch = shell_windows.Item(&VARIANT::from(i))?;
    let browser: IWebBrowser2 = disp.cast()?;
    let hwnd = browser.HWND()?;                    // общий для всех вкладок окна
    let url = browser.LocationURL()?;              // пусто для виртуальных папок
    let name = browser.LocationName()?;
    // канонический путь:
    let doc: IDispatch = browser.Document()?;
    let view: IShellFolderViewDual = doc.cast()?;
    let path = view.Folder()?.Self_()?.Path()?;    // "::{CLSID}" для виртуальных
}
```

### 8.2. Новая вкладка + навигация

```rust
// 1) найти TabView (BFS по Children, закешировать)
let tabview = find_tabview(hwnd)?;                  // class = Microsoft.UI.Xaml.Controls.TabView

// 2) нажать "+"
let add = tabview.find_first(TreeScope::Descendants,
    &PropertyCondition::new(AutomationIdProperty, "AddButton"))?;
add.get_pattern::<InvokePattern>()?.invoke()?;

// 3) дождаться нового shell browser (опрос 10-20 мс, до 2 с)
// 4) навигировать
browser.Navigate2(&VARIANT::from(location.as_str()), &empty, &empty, &empty, &empty)?;
```

### 8.3. Переключение / закрытие

```rust
tab_item.get_pattern::<SelectionItemPattern>()?.select()?;   // переключить

let close = tab_item.find_first(TreeScope::Descendants,
    &PropertyCondition::new(AutomationIdProperty, "CloseButton"))?;
close.get_pattern::<InvokePattern>()?.invoke()?;             // закрыть конкретную
```

### 8.4. События

```rust
SetWinEventHook(
    EVENT_OBJECT_CREATE, EVENT_OBJECT_LOCATIONCHANGE,
    None, Some(callback), 0, 0, WINEVENT_OUTOFCONTEXT,
);
```

Плюс `IUIAutomation::AddStructureChangedEventHandler` на окно (вкладки добавились/удалились) и `AddPropertyChangedEventHandler` на `SelectionItem_IsSelected` (активная вкладка). Реализация — через `#[implement]` из `windows-core`.

Для MVP достаточно WinEvent + опрос состава раз в 500 мс (1–17 мс на окно).

---

## 9. Что дальше

1. Выбрать вариант (A / B / C / D) и UI-стек.
2. M0-спайк на Rust: один файл, который умеет `snapshot → restore` для текущего окна.
3. Замерить реальные цифры (память, старт, restore) — и уже по ним фиксировать дизайн.
4. Дальше по фазам M1–M3.

Открытые вопросы к тебе:
* нужен ли «настоящий» rename в полосе Explorer (оверлей/инжект) или достаточно alias в нашей палитре/дашборде?
* сколько окон/вкладок в типичной сессии (влияет на UX восстановления)?
* нужен ли drag-reorder и «закреплённые» вкладки?
* готов ли на Slint (быстрее), или сразу нативный D2D (легче, но дольше)?
