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
| 3 | Трей, автозапуск, автоснимок | ⏳ следующая |
| 4 | Палитра вкладок по хоткею | — |
| 5 | Алиасы и оверлей-полоса | — |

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
  store/      JSON-хранилище, атомарная запись, schema
  explorer/   COM + UI Automation + Win32
  cli/        бинарь wxp (композиционный корень)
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
