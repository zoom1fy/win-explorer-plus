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
| Бинарь: дубли зависимостей | `windows-sys` 0.61/0.101, `syn` 2/3 | `cargo tree -d` |

Профиль release: `opt-level = "s"`, `lto = "fat"`, `codegen-units = 1`,
`panic = "abort"`, `strip = true`.

## Как повторить

```powershell
cargo build --workspace --release
.\target\release\wxp.exe doctor
.\target\release\wxp.exe doctor --json
(Measure-Command { .\target\release\wxp.exe doctor | Out-Null }).TotalMilliseconds
```

Для фаз 1–2 сюда добавятся: время снимка 20 вкладок, время восстановления
10 вкладок, память процесса при активном движке.
