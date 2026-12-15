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
# second launch opens settings of the running instance; exit by posting WM_CLOSE to class WxpTrayWindow
```
