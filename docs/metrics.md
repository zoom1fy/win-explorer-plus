# Метрики

Замеры на: Windows 11 Pro 25H2, build 26200.10251, x86_64, Rust 1.97.1.

## Фаза 0 — 2026-12-13

| Метрика | Значение | Как измерено |
|---|---|---|
| Размер `wxp.exe` (release) | **0.90 МБ** | `Get-Item target\release\wxp.exe` |
| Холодный старт `wxp doctor` | **~76 мс** | `Measure-Command` вокруг процесса |
| Пиковый working set | **13.6 МБ** | опрос `Get-Process` каждые 2 мс |
| `IShellWindows` (1 окно / 1 вкладка) | **15–16 мс** | поле `explorer.elapsed_ms` |
| `CoCreateInstance(IUIAutomation)` | **4 мс** | поле `uia.elapsed_ms` |
| Проверка записи в data dir | **< 1 мс** | поле `data.probe_ms` |

Профиль release: `opt-level = "s"`, `lto = "fat"`, `codegen-units = 1`,
`panic = "abort"`, `strip = true`.

## Фаза 1 — 2026-12-15

| Метрика | Значение | Как измерено |
|---|---|---|
| Размер `wxp.exe` (release) | **1.19 МБ** | с COM + UIA + clap |
| Unit-тесты | **56** (core 38, explorer 4, store 14) | `cargo test --workspace` |
| Интеграционный тест (3 вкладки) | **7.6–8.9 с**, 3 прогона подряд зелёные | `session_roundtrip --ignored` |
| `session capture`, release | 1 окно / 2 вкладки — **343 мс**; 3 окна / 6 вкладок — **1020 мс** | вывод команды |
| Чтение вкладок окна (после оптимизации) | **32–35 мс** | `RUST_LOG=wxp_explorer=debug` |
| Поиск `TabView` через UIA (первый раз на окно) | **~250 мс** | `read active tab` |
| `session restore`, 2 вкладки | **~4.1 с**: окно ~1.8 с, вкладка ~1.25 с, активация ~0.25 с | `RUST_LOG=wxp_explorer=debug` |
| Пиковый working set `wxp doctor` | 13.6 МБ (фаза 0, без UIA-клиента) | опрос процесса |

### Что выяснилось на живом Explorer (и заложено в код)

* `IWebBrowser2::Navigate2` **отклоняет голый `::{CLSID}`** (`E_INVALIDARG`).
  Для элементов пространства имён нужен префикс `shell:::{CLSID}`;
  `Location::as_navigate_arg` добавляет его автоматически.
* Опциональные `VARIANT*` в `Navigate2` нельзя передавать как `nullptr` —
  stub возвращает `0x800706F4`. Передаём настоящие пустые `VARIANT`.
* Только что созданная вкладка ещё грузит стартовую страницу: `Navigate2` может
  вернуть `ERROR_BUSY` (`0x800700AA`). `Worker::navigate` повторяет попытку
  каждые 80 мс до 4 с.
* `WM_CLOSE` у многовакладочного окна закрывает **активную вкладку**, а не окно.
  Для закрытия окна целиком используется UIA `WindowPattern.Close`
  (`ExplorerClient::close_window`).
* `explorer.exe /n,...`, запущенный из стороннего процесса, на этой машине
  создаёт отдельный процесс `explorer.exe` (~200 МБ), который завершается через
  несколько минут после закрытия окна. Поэтому восстановление 10 окон временно
  поднимет 10 процессов; путь открытия окна стоит пересмотреть в фазе 3.
* Свёрнутое окно может не отдавать XAML-полосу вкладок через UIA — активная
  вкладка тогда `None` (0), снимок при этом не падает.
* Полный обход дерева UIA от окна (~2 с) не используется: поиск `TabView`
  идёт BFS по `TreeScope::Children` (~250 мс один раз на окно), дальнейшие
  запросы скоупятся его поддеревом (единицы миллисекунд).
* Временное чтение путей: `LocationURL` (одно свойство) + percent-decode для
  файловых папок; цепочка `Document.Folder.Self.Path` — только для виртуальных
  (`::{CLSID}`), где URL пустой. Это убрало ~280 мс на перечисление.

## Фаза 2 — 2026-12-15

| Метрика | Значение | Как измерено |
|---|---|---|
| Размер `wxp.exe` (release) | **1.28 МБ** | с пресетами и историей |
| Unit-тесты | **77** (core 47, explorer 4, store 26) | `cargo test --workspace` |
| Интеграционный тест (3 вкладки) | 1 passed, ~10 с | `session_roundtrip --ignored` |
| `wxp preset save` (release) | **296 мс** (1 окно / 2 вкладки) | вывод команды |
| `wxp preset restore` (release, 2 вкладки) | **3.6 с** (окно + 2 вкладки) | вывод команды |
| `wxp session capture` (release) | 342 мс (1 окно / 2 вкладки) | вывод команды |
| Ring истории сессий | 7 сохранений → 5 записей, новые первыми | unit-тест store |

Проверено на живом CLI (release, без затрагивания чужих окон):

* `preset list` / `show` по имени, полному id и префиксу; неоднозначный префикс `1111` → код **2** и список кандидатов; несуществующее имя → код **1**;
* `preset alias` — установка, очистка через `--clear` и `-`, выход за диапазон → ошибка, алиас виден в `show`;
* `preset rename` (сохраняет id, запрещает дубль имени без учёта регистра), `preset rm --yes` (удаляет файл и `.bak`);
* `preset save` снимает текущие окна, дубль имени (в другом регистре) отклоняется;
* `preset restore --dry-run` печатает план; реальный `preset restore --yes` открыл временное окно с вкладками `C:\Windows` + «Главная», окно проверено через `ShellWindows` и закрыто через UIA;
* `session history` показывает ring (новые первыми), `--json` отдаёт массив записей;
* stderr по умолчанию показывает только предупреждения (`warn`), info/debug пишутся в файл; `RUST_LOG` переопределяет оба фильтра.

## Фаза 3 — 2026-12-15

| Метрика | Значение | Как измерено |
|---|---|---|
| Размер `wxp-desktop.exe` (release) | **1.04 МБ** | `Get-Item target\release\wxp-desktop.exe` |
| Размер `wxp.exe` (release) | 1.28 МБ | не изменился |
| Unit-тесты | **91** (core 52, explorer 4, store 31, desktop 4) | `cargo test --workspace` |
| Интеграционный тест (3 вкладки) | 1 passed, ~10 с | `session_roundtrip --ignored` |
| Память трея (idle) | **23.5 МБ working set / 7.1 МБ private** | `Get-Process` через 4 с после старта |
| Idle CPU | **78 мс за 10 с** = 0.8% одного ядра (0.03% от 28 логических ядер) | `TotalProcessorTime` |
| Потоки / handles | 12 / 247 | `Get-Process` |
| Первый автоснимок | через ~2.3 с после старта (poll 1 с + debounce 0.5 с) | метки времени в `wxp-desktop.log` |
| Автоснимок при изменении | 2 окна при открытом временном окне → 1 окно после закрытия; история 3 записи | `wxp session show --json` / `session history --json` |

Live-проверки `wxp-desktop` (release, `WXP_DATA_DIR` = временная папка, реальные данные не затронуты):

* **старт**: процесс жив, скрытое окно `WxpTrayWindow` создано, `settings.json` создан с дефолтами, пишется `logs\wxp-desktop.log.*`, появились `session.json` и первая запись в `sessions/`;
* **автоснимок**: временное окно, открытое через `wxp session restore`, через ~3–4 с попало в `session.json` (2 окна, вкладки временного окна и окна пользователя); после закрытия окна снимок вернулся к 1 окну; в истории 3 записи;
* **single instance**: второй запуск завершился с кодом 0, остался один процесс `wxp-desktop`, первый открыл окно настроек `WinExplorer+ Settings` (класс `WxpSettingsWindow`, 496×249); UIA видит оба чекбокса и кнопки OK/Cancel;
* **настройки**: переключение «Autosave the session in the background» через UIA + OK меняет `settings.json` (On → Off → On) и закрывает окно; значение `WinExplorerPlus` в `HKCU\...\Run` не создавалось (автозапуск не трогали);
* **восстановление после «ребута»**: `session.json` со старым `captured_at` → при старте появляется диалог `WinExplorer+` с вопросом «Restore the previous session (1 window(s), 1 tab(s))?» и кнопками Да/Нет; нажатие «Да» восстановило окно `C:\Windows` (1 вкладка), автоснимок зафиксировал 2 окна / 3 вкладки; окно закрыто через UIA;
* **выход**: `WM_CLOSE` скрытому окну `WxpTrayWindow` → процесс завершился, временные папки удалены, на рабочем столе осталось только окно пользователя.

Не автоматизировано (покрыто юнит-тестами/кодом): клики по popup-меню трея (пункты вызывают те же сервисы, что проверены через CLI и UIA-действия), переключение галочки автозапуска в реестре (чтобы не менять HKCU во время теста; `command_line()` покрыт юнит-тестом), визуальный вид иконки трея (стандартная `IDI_APPLICATION`).

## Фаза 4 — 2026-12-15

| Метрика | Значение | Как измерено |
|---|---|---|
| Размер `wxp-desktop.exe` (release) | **1.08 МБ** | `Get-Item target\release\wxp-desktop.exe` |
| Размер `wxp.exe` (release) | 1.28 МБ | не изменился |
| Unit-тесты | **95** (core 52, explorer 4, store 31, desktop 8) | `cargo test --workspace` |
| Интеграционный тест (3 вкладки) | 1 passed, ~12.5 с | `session_roundtrip --ignored` |
| Открытие палитры | **23–31 мс** первый раз, **8–15 мс** повторно | `palette opened elapsed_ms` в `wxp-desktop.log` (debug; цель < 50 мс) |
| Память трея (idle, 3 окна / 5 вкладок) | **24.4 МБ working set / 7.4 МБ private** | `Get-Process` через 4 с после старта |
| Память с открытой палитрой | **38.5 МБ working set / 14.3 МБ private** | первый показ палитры; после скрытия 39.0 / 14.7 МБ |
| Память с hardware D2D (для сравнения) | 59.2 МБ working set / 60.8 МБ private | тот же замер с `D2D1_RENDER_TARGET_TYPE_DEFAULT` |
| Idle CPU (autosave poll 1 с включён) | **281 мс за 10 с** = 2.8% одного ядра | `TotalProcessorTime`, 3 окна / 5 вкладок |
| CPU с открытой палитрой | 359 мс за 5 с (базовый poll + обновление кэша + мигание курсора) | `TotalProcessorTime` |
| Потоки / handles (idle) | 12 / 255 | `Get-Process` |

Live-проверки `wxp-desktop` (release, `WXP_DATA_DIR` = временная папка, реальные данные и окна пользователя не затронуты):

* **хоткей**: реальное нажатие `Ctrl+Shift+E` открывает `WxpPaletteWindow` и делает его foreground-окном; в логе `palette opened elapsed_ms=...`; пункт «Open palette  (Ctrl+Shift+E)» добавлен в меню трея (тот же `open_palette`);
* **внешний вид**: по скриншотам проверены DWM backdrop, скруглённые углы, строка поиска с курсором, подсветка выбранной строки с accent-полосой, активная вкладка с точкой, футер с подсказками; тема/акцент читаются при открытии (тёмная проверена скриншотами, светлая ветка отрисовывалась при переключённой теме системы);
* **поиск и переход**: ввод `windows` сузил список до вкладки `Windows — C:\Windows`; `Enter` переключил вкладку во временном окне Explorer, скрыл палитру и передал фокус этому окну (`GetForegroundWindow` = HWND временного окна);
* **режим команд `>`**: `> settings` → `Enter` открыл `WxpSettingsWindow` и скрыл палитру; `> save current as preset` сохранил пресет (1 файл в `presets/`); `> restore preset` показал строку «Restore preset: Preset … (3w/6t)»;
* **закрытие вкладки**: `Ctrl+Del` закрыл выбранную вкладку `C:\Windows` (2→1 вкладок по `Shell.Application.Windows()`), причём временное окно было свёрнуто — сработало восстановление `SW_SHOWNOACTIVATE` перед UIA; палитра осталась открытой;
* **сохранение пресета**: `Ctrl+S` скрыл палитру и сохранил пресет (`presets/` = 1 файл);
* **фокус и мышь**: клик по области поиска не активирует выбранную строку (исправлено); реальный клик по другому окну скрывает палитру через `WM_ACTIVATE(WA_INACTIVE)`; `Esc` скрывает; выход `WM_CLOSE` окну `WxpTrayWindow` завершает процесс;
* **очистка**: временное окно Explorer закрыто через UIA `WindowPattern.Close`, временные папки удалены, на рабочем столе остались только окна пользователя.

Не автоматизировано (покрыто кодом/общими путями): прокрутка колесом и клик по строке мышью (используют те же `row_at`/`select_row`/`activate`, что проверены клавиатурой), выполнение команд «Restore last session», «Save current session» и «Restore preset» из палитры (вызывают те же сервисы, что проверены через CLI/меню в фазах 1–3; `Open settings` и `Save current as preset` проверены live), отдельный скриншот светлой темы после перехода на программный render target, произвольный DPI/многомониторность (DPI-масштабирование читается из монитора курсора).

## Фаза 5 — 2026-12-15

| Метрика | Значение | Как измерено |
|---|---|---|
| Размер `wxp-desktop.exe` (release) | **1.13 МБ** | `Get-Item target\release\wxp-desktop.exe` |
| Размер `wxp.exe` (release) | 1.28 МБ | не изменился |
| Unit-тесты | **108** (core 57, explorer 4, store 34, desktop 13) | `cargo test --workspace` |
| Интеграционный тест (3 вкладки) | 1 passed, ~9.0 с | `session_roundtrip --ignored` |
| Память трея (idle, 3 окна / 5 вкладок) | **24.5 МБ working set / 7.3 МБ private** | `Get-Process` через 4 с после старта; вкл. поток тултипа |
| Память с открытой палитрой | **38.8 МБ working set / 14.3 МБ private** | первый показ палитры |
| Idle CPU (autosave poll 1 с + поток тултипа) | **391 мс за 10 с** = 3.9% одного ядра | `TotalProcessorTime`; машина активно использовалась, 3 окна / 5 вкладок |
| CPU с открытой палитрой | 313 мс за 5 с | `TotalProcessorTime` |
| Потоки / handles (idle) | 13 / 259 | `Get-Process` (добавлен поток `wxp-alias-tip`) |
| Открытие палитры | 8–31 мс в штатных прогонах; один выброс 253 мс | `palette opened elapsed_ms`; выброс — при активной нагрузке на машине |
| Размер hover-тултипа «Win Docs» | 75×29 px | `GetWindowRect` в live-тесте |

Позже дефолтный хоткей изменён с `Ctrl+Alt+Space` на `Ctrl+Shift+E` (регистрация `MOD_CONTROL | MOD_SHIFT`, меню трея и тексты обновлены); live-проверка реального нажатия нового хоткея — после перезапуска уже запущенного экземпляра `wxp-desktop`.

Live-проверки `wxp-desktop` (release, `WXP_DATA_DIR` = временная папка, реальные данные и окна пользователя не затронуты; временное окно Explorer создано через `wxp session restore`):

* **F2 live-алиас**: в палитре ввод `windows` выбрал вкладку `C:\Windows` временного окна; `F2` открыл inline-редактор (placeholder «New alias (empty clears)», футер «Enter save alias / Esc cancel / empty clears alias»); ввод `Win Docs` + `Enter` сохранил алиас — строка показывает заголовок `Win Docs` и вторую строку `Windows · C:\Windows`, поиск `win docs` находит вкладку, в `aliases.json` появилась запись `{ window, index: 0, location: C:\Windows, alias: "Win Docs" }`;
* **отмена и очистка**: `F2` + Backspace×3 + `Esc` оставили палитру открытой и алиас без изменений; `F2` + очистка поля + `Enter` записали пустой `aliases: []` и вернули строке исходный заголовок `Windows`;
* **перезапуск**: после `WM_CLOSE` и повторного запуска с тем же `WXP_DATA_DIR` палитра по запросу `win docs` снова показывает `Win Docs` — `pending_aliases` из `aliases.json` применились к вкладке при старте;
* **hover-тултип**: при наведении курсора на вкладку `Windows` временного окна (центр из UIA `BoundingRectangle`) через ~350 мс появилось окно `WxpAliasTip` (visible=true, 75×29 px, тёмный фон, скруглённые углы, текст `Win Docs`); при переходе на вторую вкладку без алиаса и при уводе курсора тултип скрылся и не показывался; в логе `showing alias tooltip window=... index=0 alias=Win Docs`; скриншот проверен;
* **реконсиляция алиасов**: unit-тесты покрывают LCS (`reconcile`, вставка/удаление/дубликаты/регистр путей), перенос алиаса при навигации вкладки на месте, сдвиг индексов при закрытии вкладки и применение persisted-записей по `(window, location)`; live проверен кросс-перезапуск;
* **классический тултип не подошёл**: в этом бинаре без манифеста ComCtl32 v6 `tooltips_class32` ANSI-only — `TTM_ADDTOOLW` возвращал 0, `TTM_ADDTOOLA` работал; поэтому сделан собственный GDI-popup `WxpAliasTip` с Unicode-текстом;
* **очистка**: временное окно Explorer закрыто через UIA `WindowPattern.Close`, temp-папки удалены, на рабочем столе остались окна пользователя; процесс `wxp-desktop` завершён.

Осознанно не сделано в фазе 5 (запись на 2026-12-15): оверлей-полоса поверх WinUI `TabView` (5.3–5.4) — по критерию плана она допускается только при пиксель-перфекте и сохранении нативного hover/scroll/accessibility; выбран разрешённый fallback «алиасы в палитре + тултип», не меняющий Explorer. Junction-алиасы (5.5) пропущены как опциональные. Не автоматизировано: многомониторный/высокий DPI-кейс тултипа (клампинг по work area и масштаб шрифта по DPI реализованы, live проверен текущий монитор), live-проверка переноса алиаса при закрытии/вставке вкладки (покрыта unit-тестами), повторное применение алиасов после смены HWND окна Explorer (ключ по плану — `(hwnd, index)`).

## Фаза 5.3 — оверлей-полоса вкладок (прототип и доработка по фидбеку) — 2026-12-16

Оверлей реализован поверх нативной WinUI `TabView` отдельным owned-окном без
инжекта в `explorer.exe`: адаптивные вкладки, компактный overflow-скролл с
шевронами и колесом, анимации hover/active/перекомпоновки, высокоточный таймер
следования. Остаются на фазу 6: правый клик/контекстное меню, accessibility-слой,
live-проверка многомониторного/высокого DPI.

| Метрика | Значение | Как измерено |
|---|---|---|
| Размер `wxp-desktop.exe` (release) | **1.25 МБ** (1 306 624 байт) | `Get-Item target\release\wxp-desktop.exe` |
| Размер `wxp.exe` (release) | 1.29 МБ (1 348 608 байт) | `Get-Item target\release\wxp.exe` |
| Unit-тесты | **125** (core 61, explorer 4, store 34, desktop 26) | `cargo test --workspace` |
| Интеграционный тест (3 вкладки) | 1 passed, 10.37 с | `session_roundtrip --ignored` |
| Память трея (idle, 1 видимое окно / 3 вкладки, оверлей видим) | **35.1 МБ working set / 14.1 МБ private**, handles 319, threads 20 | `Get-Process` через 5 с idle (release, без debug-логов) |
| CPU idle (autosave poll 1 с + live-кэш) | **94–234 мс за 5 с** (1.9–4.7% одного ядра; зависит от фоновой нагрузки, вклад даёт воркер UIA/COM) | `TotalProcessorTime` |
| Следование за окном | 4000 px/s: **maxLag 4 px, avg 0.97 px**; 11695 px/s: **maxLag 6 px, avg 0.85 px** | 120 шагов `SetWindowPos(SWP_ASYNCWINDOWPOS)` с шагом 1/0.5 мс, синхронный опрос `GetWindowRect` цели и оверлея |
| Возврат после сворачивания | **18 мс** (в тот же опрос, что target normal; `ovVisAt=18`, `ovCorrectAt=18`) | `ShowWindow(SW_MINIMIZE)` → 300 мс → `SW_RESTORE`, потоковый опрос `IsWindowVisible`/`GetWindowRect` с шагом < 0.1 мс; раньше 800–960 мс |
| Сворачивание / maximize / unmaximize | скрытие за 3 мс до `iconic` (5 мс); после maximize/unmaximize rect догоняет за ≤1–2 мс, ширина стабильна | потоковый `ShowWindow` + опрос `GetWindowRect` цели и оверлея |
| Владелец окна | `owned=true` | `SetWindowLongPtrW(GWLP_HWNDPARENT)` + лог `created ... owned=true` |

Live-проверки release-сборки (изолированная `WXP_DATA_DIR`, временные окна Explorer;
скриншоты снимались `PrintWindow(PW_RENDERFULLCONTENT)`, не забирая фокус):

* **много вкладок**: окно со всеми 12 вкладками показывает компактные вкладки
  (96–132 DIP) с многоточием и тонкими сепараторами, 6–7 вкладок в видимой области,
  закреплённые «+» и шевроны ‹ ›; 3 вкладки — обычная ширина, «+» сразу после
  последней; колесо (`WM_MOUSEWHEEL -360`) и клик по шеврону (`-180 px`) плавно
  прокручивают полосу, активная вкладка остаётся видимой;
* **клик и подсветка**: клик по неактивной вкладке сразу (≤90 мс) переносит
  активную подсветку и крестик, crossfade старого крестика виден в промежуточном
  кадре; UIA `activate` подтверждает вкладку в фоне;
* **закрытие и «+»**: после клика по крестику вкладка закрыта уже к 80 мс (кадр
  показывает «+» в середине анимации переезда), к 230 мс раскладка успокоилась;
  клик по «+» приглушает глиф на время UIA, новая вкладка «Главная» появляется
  активной к 550 мс с анимацией роста;
* **баг «плюсик не сместился»**: 3 вкладки → клик по крестику активной → через 25 мс
  `ShowWindow(SW_MINIMIZE)` → 350 мс → `SW_RESTORE`; сразу после восстановления
  (через 120 мс) полоса уже показывает оставшиеся вкладки, «+» стоит вплотную к
  последней — без ожидания 5-секундного fallback; на ресайзе ширины раскладка
  пересчитывается мгновенно;
* **drag**: реальный drag пустой полосы двигает окно Explorer, оверлей следует за
  ним; синтетический быстрый прогон 4000–11700 px/s даёт maxLag 4–6 px (≤1–2 мс);
* **hover-тултип поверх оверлея**: окно 820 px с 6 сжатыми вкладками (заголовки
  обрезаны); наведение на первую вкладку → `WxpAliasTip` visible 73×29 px в
  (206,210) с полным текстом `Windows` (проверено `PrintWindow`), уход курсора —
  скрыт; наведение на вторую → 75×29 px в (309,210). Тултип берёт данные из
  `OverlayHoverRegistry` (алиас или обрезанный заголовок) без UIA-запросов; для
  вкладок с алиасом показывается алиас, на крестике подсказка подавляется;
* **лаги сворачивания/разворачивания (исправлено)**: выяснилось, что UIA `TabView`
  после maximize/unmaximize кратковременно отдаёт ширину из предыдущего состояния
  (max → `w=884` при окне 1936, unmax → `w=1920` при окне 900); старый сдвиг кэша
  складывал полосу в полоску шириной 14 px и через ~200–250 мс возвращал неверную ширину,
  а fade-in (`reveal` 0→1) добавлял визуальную задержку после restore. Теперь
  `StripInsets` в DIP выводят `tab_view` из `GetWindowRect` сразу, несовместимые
  UIA-ответы отбрасываются (`discarding inconsistent view geometry`), fade-in убран,
  idle-опрос 2 мс. Release-замер: minimize `iconicAt=5ms`, `ovHiddenAt=3ms`;
  restore `targetNormalAt=18ms`, `ovVisAt=18ms`, `ovCorrectAt=18ms`; max/unmax
  rect догоняет за ≤1–2 мс без прыжков ширины;
* **шов фона у кнопок окна (исправлено)**: DWM backdrop прозрачного попапа на
  машине пользователя давал отличающийся от заголовка Explorer тон (оливковый против
  тёмно-синего у нативных кнопок). Теперь `sample_titlebar_color` снимает цвет
  `PrintWindow`-пробой в тонкой полосе под кнопками свернуть/развернуть/закрыть;
  live-проверка: фон оверлея `RGB(0,10,35)`, нативный заголовок `RGB(0,10,36)` —
  шов на границе резерва кнопок отсутствует;
* **управление пресетами**: временный каталог с пресетами `Work` и `Home`; в палитре
  `> rename preset: work` → inline-редактор с подсказкой «Type a new preset name» и
  футером «Enter save name / Esc cancel»; после ввода `Office` пресет переименован
  (`id` сохранён, `wxp preset list` показывает `Office`); `> delete preset: home` →
  диалог «Delete preset "Home"? This cannot be undone.» → `Yes` → пресет и его файл
  удалены, остался только `Office`. В трее каждый пресет — подменю `Restore /
  Rename… / Delete…`, использующее те же обработчики;
* **оверлей после восстановления пресета (исправлено 2026-12-17)**: раньше
  `busy` останавливал обновление `TabIndex` на всё время restore, и новый Explorer
  показывал нативную полосу вкладок 4–6 с — до следующего poll monitor уже после
  завершения восстановления. Теперь `RestoreSink::window_opened`/`tab_opened`/
  `finished` из `DesktopSink` обновляют кэш по ходу restore. Live-прогон с пресетом
  из 5 вкладок (`placement=maximized`): окно открыто в `09:51:42.660`, оверлей создан
  в `09:51:43.283` и получил геометрию в `09:51:43.355`, тогда как вкладки
  продолжали открываться до `09:51:46.487`; холодный первый UIA-запрос занял ~0.62 с,
  после чего нативная полоса закрыта оверлеем без minimize/restore;
* **нативные иконки папок в оверлее (2026-12-17)**: вместо глифа `Segoe Fluent
  Icons` рисуется стандартная жёлтая папка Windows из `SHGetStockIconInfo(SIID_FOLDER)`
  (small 16 px на 100% DPI, large 32 px на повышенном; `GetIconInfo` + `GetDIBits`
  → premultiplied BGRA → `ID2D1Bitmap`). Цветные вкладки получают тонированную копию с
  сохранённой светотенью; при отказе загрузки остаётся прежний глиф-fallback.
  Live-проверка (debug, временный `WXP_DATA_DIR`): оверлей поверх окна Explorer
  отрисован через `PrintWindow` — видны нативные жёлтые папки без предупреждений
  `stock folder icon unavailable`; unit-тест `tinted_icon_preserves_shading_and_alpha`
  проверяет тонировку;
* **полировка палитры**: цвет вкладки — квадратный swatch, активная — accent-точка,
  текст не заходит под индикаторы; при 12 вкладках справа появился скроллбар
  (thumb переезжает при прокрутке), длинный запрос показывает хвост с курсором,
  редактор алиаса подчёркивается accent-линией;
* **hover после прокрутки оверлея**: подсветка пересчитывается по целевой
  раскладке (unit-тест `hover_recomputes_against_target_layout_after_scroll`),
  хитбокс тултипа ограничен высотой вкладки (34 px), запись реестра очищается при
  закрытии окна/оверлея;
* **F2/F3**: через сообщения палитры (`WM_HOTKEY`, `F2`, ввод, `Enter`, `F3`, `Esc`)
  получены `aliases.json` schema 2 с записью
  `{ window: 1183572, index: 0, location: C:\Windows, alias: "FinalTab", color: "red" }`
  и `palette opened elapsed_ms=21`; визуальный рендер алиаса/цвета проверен
  скриншотом на том же коде до финальной правки;
* **unit-тесты оверлея**: `overlay_bounds` (резерв кнопок окна), `plan_strip`
  («+» следует за вкладками и сдвигается после закрытия; 6 длинных вкладок
  сжимаются до ≥84 DIP без overflow; 20 вкладок → компактные 96–132 DIP, шевроны,
  активная подкручена в видимую область), clamp ручной прокрутки, `hit_test`
  (активный/наведённый крестик, «+», шевроны, пустая зона), `hover_info`
  (алиас, обрезанный заголовок, подавление на крестике, отсутствие для обычной
  вкладки), пересчёт hover после прокрутки, `StripInsets` (maximize/restore и
  отбрасывание stale-ширины) и `approach_f32` (снап и признак движения);
* **очистка**: временные данные, JSON-сессии и скриншоты удалены, scratch-окна
  закрыты, тестовый `wxp-desktop` завершён через `WM_CLOSE` трея, окно пользователя
  не затронуто.

Ограничения: нет правого клика/контекстного меню и accessibility-слоя;
многомониторный/высокий DPI оверлея live не проверялся (DPI читается через
`GetDpiForWindow`, масштаб применяется ко всем метрикам и шрифтам).

## Уточнение семантики пресетов — 2026-12-17

Пресет теперь описывает одно рабочее окно Explorer со всеми его вкладками:
`PresetService::save_current` берёт верхнее не свёрнутое окно (Z-order из
`Explorer::windows()`, свёрнутые — только fallback), а `preset restore` открывает
одно окно с сохранёнными вкладками. Старые многооконные пресеты читаются и
восстанавливаются как раньше; полные сессии по-прежнему хранят все окна.

Live-проверка CLI (release, временный `WXP_DATA_DIR`, окно пользователя
`hwnd=197912` не затрагивалось):

* временное окно с 5 вкладками (`Windows`, `System32`, `Ivan`, `Documents`,
  `Public`), bounds `140,160 900x580`, активная вкладка 2;
* `wxp preset save Work` — **621 мс**; в `presets/<uuid>.json` ровно 1 окно,
  5 вкладок, `active_tab=2`, сохранены bounds и порядок путей;
* временное окно закрыто, `wxp preset restore Work --yes` — **6424 мс**;
  открылось одно новое окно (5 вкладок, активная 2, те же bounds), захват
  `wxp session capture` подтвердил все 5 путей; окно закрыто после проверки;
* unit-тесты: topmost non-minimized выбор, fallback на свёрнутое окно без
  активной вкладки, компактная метка `5t` против `2w/5t` у legacy-пресета.

## Как повторить

```powershell
cargo build --workspace --release
.\target\release\wxp.exe doctor
.\target\release\wxp.exe doctor --json
$env:RUST_LOG = "wxp_explorer=debug,wxp=info"
.\target\release\wxp.exe session capture
.\target\release\wxp.exe session show
.\target\release\wxp.exe session restore --dry-run
cargo test -p wxp-explorer --features integration --test session_roundtrip -- --ignored --nocapture

# tray app against an isolated data directory
$env:WXP_DATA_DIR = "$env:TEMP\wxp-desktop-check"
.\target\release\wxp-desktop.exe
# Ctrl+Shift+E opens the palette; F2 edits the selected tab alias; F3 cycles tab color;
# hover a tab with an alias or truncated title to see the tooltip; the overlay strip shows aliases/colors
# in every visible Explorer window (mouse wheel / < > scroll compact tabs);
# logs contain "palette opened elapsed_ms=..."
# second launch opens settings of the running instance; exit by posting WM_CLOSE to class WxpTrayWindow
```
