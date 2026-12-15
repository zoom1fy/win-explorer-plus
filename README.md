# WinExplorer+

Сессии, пресеты и вкладки для проводника Windows 11.

Приложение работает **поверх** стандартного `explorer.exe`: не патчит систему,
не инжектит DLL и не требует прав администратора. Оно читает окна и вкладки
через публичные COM/UI Automation API, сохраняет их в пресеты и восстанавливает.

## Статус

| Фаза | Что | Статус |
|---|---|---|
| 0 | Каркас workspace, линты, CI, `wxp doctor` | ✅ готово |
| 1 | Сессии: снимок и восстановление всех окон/вкладок | ✅ готово |
| 2 | Пресеты: именованные наборы, CRUD, алиасы, история сессий | ✅ готово |
| 3 | Трей-приложение, автозапуск, автоснимок, восстановление после ребута | ✅ готово |
| 4 | Палитра вкладок и команд по хоткею, нативный UI | ✅ готово |
| 5 | Live-алиасы вкладок в палитре и hover-тултип; оверлей-полоса отложена | ✅ алиасы и тултип |

## Требования

* Windows 11 (проверено на 25H2, build 26200);
* Rust 1.97.1 (закреплён в `rust-toolchain.toml`);
* MSVC toolchain (Visual Studio Build Tools).

## Сборка и запуск

```powershell
cargo build --release
cargo run -p wxp-cli -- doctor
cargo run -p wxp-cli -- doctor --json
```

Бинарь: `target\release\wxp.exe`.

## CLI

```
wxp doctor [--json]                          # диагностика окружения и интеграции
wxp session capture [--out <file>]           # снять все окна и вкладки в session.json
wxp session show [<file>] [--json]           # показать сохранённую сессию
wxp session history [--json]                 # последние 5 снимков (newest first)
wxp session restore [<file>] [--dry-run] [--no-bounds] [--yes]

wxp preset save <name>                       # сохранить текущие окна и вкладки как пресет
wxp preset list [--json]
wxp preset show <name|id> [--json]
wxp preset restore <name|id> [--dry-run] [--no-bounds] [--yes]
wxp preset rename <name|id> <new-name>
wxp preset rm <name|id> [--yes]
wxp preset alias <name|id> <tab-index> <alias|->   # алиас вкладки; `-` или `--clear` очищает
```

`session restore` и `preset rm` без `--yes` спрашивают подтверждение,
`--dry-run` печатает план и ничего не открывает. Код возврата `3` означает
частичное восстановление (подробности — в отчёте), `2` — неоднозначную ссылку
на пресет (`1111` совпал с несколькими id).

Пресеты: `<name|id>` — имя (без учёта регистра), полный UUID или его hex-префикс
(от 4 символов, дефисы игнорируются). `<tab-index>` в `preset alias` — сквозной
0-based индекс по всем вкладкам пресета (окна по порядку, вкладки внутри окна по
порядку); индексы видны в `preset show`. Пресеты лежат в
`%APPDATA%\WinExplorerPlus\presets\<uuid>.json`, история сессий — в `sessions/`.

Настройка пути данных: переменная `WXP_DATA_DIR` (по умолчанию
`%APPDATA%\WinExplorerPlus`).

## Трей-приложение

`wxp-desktop.exe` (`target\release\wxp-desktop.exe`) живёт в области уведомлений:

* **правый клик** по иконке — меню: «Restore last session», «Save current session»,
  «Save current as preset» (имя `Preset YYYY-MM-DD HH-MM-SS`), список пресетов
  (клик — восстановить), «Settings…», «Exit»;
* **левый клик** — окно настроек (галочки «Start with Windows (tray)» и
  «Autosave the session in the background», кнопки OK / Cancel);
* **палитра (глобальный хоткей `Ctrl+Alt+Space`)**: окно `WinExplorer+ Palette`
  поверх всех окон с DWM backdrop, скруглёнными углами, тёмной/светлой темой и
  DPI-масштабированием. В обычном режиме вкладки всех окон Explorer ищутся по
  заголовку и пути (токены без учёта регистра); префикс `>` включает режим
  команд: «Restore last session», «Save current session», «Save current as
  preset», «Restore preset: …», «Open settings». `Enter` — перейти к вкладке или
  выполнить команду, `Ctrl+Del` — закрыть выбранную вкладку, `Ctrl+S` — сохранить
  текущую сессию как пресет, `F2` — переименовать выбранную вкладку (Enter
  сохраняет алиас, Esc отменяет, пустое значение снимает алиас), `Esc` — закрыть;
  строки и прокрутка работают мышью. Пункт «Open palette  (Ctrl+Alt+Space)» также
  есть в меню трея;
* **live-алиасы вкладок**: алиас показывается заголовком строки в палитре (рядом
  остаётся исходное имя и путь), участвует в поиске и сохраняется в
  `%APPDATA%\WinExplorerPlus\aliases.json`; при перезапуске приложения
  применяется к тем же вкладкам, при изменении состава вкладок переносится по
  `(hwnd, index)` с LCS-реконсиляцией по location. При наведении на вкладку с
  алиасом в проводнике через ~350 мс появляется нативный hover-тултип с алиасом;
* **один экземпляр**: второй запуск не создаёт второй процесс, а открывает
  настройки уже запущенного приложения;
* **автозапуск**: `wxp-desktop.exe --background`; галочка в настройках пишет
  `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` значение `WinExplorerPlus`;
* **автоснимок**: раз в секунду проверяет окна Explorer и после 500 мс
  стабильности сохраняет `session.json` (история — последние 5 в `sessions/`);
  пустой список окон (например, при перезапуске Explorer) снимок не затирает;
* **после ребута**: если `session.json` снят до текущей загрузки системы, при
  старте спрашивает «Restore the previous session?» (Yes/No) и без согласия
  ничего не открывает;
* **прогресс**: во время восстановления подсказка значка показывает
  `Restoring: window 1/2 — tab 3/5`, по завершении приходит уведомление;
* **настройки** (`%APPDATA%\WinExplorerPlus\settings.json`):
  `autosave.enabled`, `autosave.poll_interval_ms` (1000), `autosave.debounce_ms`
  (500), `startup.prompt_restore` (true); значения вне разумных границ
  клампятся, битый JSON уходит в `corrupt/` и заменяется дефолтами;
* **выход**: «Exit» в меню или `WM_CLOSE` скрытому окну класса `WxpTrayWindow`;
* логи: `%APPDATA%\WinExplorerPlus\logs\wxp-desktop.log.YYYY-MM-DD`.

Иконка трея пока стандартная (`IDI_APPLICATION`); собственный значок — в следующих фазах.
Оверлей-полоса поверх нативной полосы вкладок Explorer осознанно отложена: по плану
она допускается только при пиксель-перфекте и сохранении нативного hover/scroll и
accessibility; сейчас алиасы живут в палитре и hover-тултипе и не меняют Explorer.

## Тесты

```powershell
cargo test --workspace
cargo test -p wxp-explorer --features integration --test session_roundtrip -- --ignored --nocapture
```

Интеграционный тест создаёт собственное временное окно Explorer, снимает его,
закрывает и восстанавливает; чужие окна не затрагиваются.

## Структура

```
crates/
  core/       домен, порты, сценарии (без Windows и без I/O)
  logging/    общий init tracing для бинарей (файл + stderr)
  store/      JSON-хранилище, атомарная запись, schema, настройки
  explorer/   COM + UI Automation + Win32
  cli/        бинарь wxp (сессии, пресеты, диагностика)
  desktop/    бинарь wxp-desktop (трей, автозапуск, автоснимок, настройки, палитра, алиасы/тултип)
docs/
  research.md     исследование и проверенные факты
  architecture.md границы, модель, потоки, тесты
  roadmap.md      фазы, задачи, критерии приёмки
```

## Принципы

* ядро не знает про Windows — только домен и порты;
* `IShellWindows` для чтения (2–20 мс), UI Automation только для действий;
* планирование восстановления — чистая функция, отдельно от исполнения;
* никакого `tokio`, никаких глобальных состояний, никаких `utils`;
* `unwrap`/`expect` запрещены в библиотеках (см. `clippy.toml`).

## Документация

* [Исследование](docs/research.md)
* [Архитектура](docs/architecture.md)
* [План разработки](docs/roadmap.md)
* [Метрики](docs/metrics.md)
* [ADR-0001](docs/adr/0001-architecture.md)
* Правила для агентов: [`AGENTS.md`](AGENTS.md) и [`.opencode/skills/rust-best-practices`](.opencode/skills/rust-best-practices/SKILL.md)

## Лицензия

MIT.
