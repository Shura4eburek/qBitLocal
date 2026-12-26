# Сидер канала обновлений `qbl-seed` на Windows

Постоянный headless-узел `qbl-seed` хранит и раздаёт последние версии канала обновлений, чтобы клиенты могли скачивать их даже при выключенном ПК издателя.

## 1. Сборка и установка

Из корня репозитория:

```powershell
cargo build --release -p qbl-tools
```

Бинарь появится в `target\release\qbl-seed.exe` (или в `%CARGO_TARGET_DIR%\release\qbl-seed.exe`, если задана переменная `CARGO_TARGET_DIR`).

Скопируйте его в каталог пользователя, например `%LOCALAPPDATA%\qbl-seed\`:

```powershell
$dir = "$env:LOCALAPPDATA\qbl-seed"
New-Item -ItemType Directory -Force $dir | Out-Null
Copy-Item target\release\qbl-seed.exe $dir\
```

Если используется `CARGO_TARGET_DIR`, копируйте из `"$env:CARGO_TARGET_DIR\release\qbl-seed.exe"`.

## 2. Конфигурация `seed.toml`

Создайте `%LOCALAPPDATA%\qbl-seed\seed.toml` (подробное описание полей — в [contracts/cli.md](../specs/002-update-channel/contracts/cli.md), раздел `qbl-seed`):

```toml
channel = "<ID>"
publisher = "qblpk1…"
keep = 3
# На Windows data_dir по умолчанию — %LOCALAPPDATA%\qbl-seed
# data_dir = 'C:\Users\<user>\AppData\Local\qbl-seed'
relay = ""                                          # пусто = публичные relay n0
log_file = 'C:\Users\<user>\AppData\Local\qbl-seed\seed.log'
bootstrap = []                                      # необязательно: endpoint ID других узлов
```

Значения `channel` и `publisher` берутся из вывода `qbl-publish channel new`.

> Пути с `~/` на Windows раскрываются только при заданной переменной `HOME`, поэтому для явного указания `data_dir` и `log_file` используйте полный путь (в одинарных кавычках `'…'` обратные слеши не требуют экранирования) либо оставьте `data_dir` незаданным — тогда автоматически используется `%LOCALAPPDATA%\qbl-seed`.

### Зеркало файлов (`--blobs`)

Сид может раздавать по хешу (BLAKE3) все файлы папки, например моды. Тогда он объявляет себя **зеркалом**, и клиенты спрашивают его раньше остальных участников:

```toml
blobs = ['D:\mods']          # одна или несколько папок, подпапки тоже
```

То же из командной строки: `qbl-seed run --blobs D:\mods` (флаг можно повторять). Папка переобходится раз в 60 с: новые и изменённые файлы хешируются в фоне, удалённые снимаются с раздачи. В журнале появляется строка `blobs.scan files=… bytes=… added=… removed=…`. Хеши кэшируются по размеру и времени изменения, поэтому после перезапуска файлы заново не хешируются. Хеш и размер файла для каталога печатает `qbl-publish hash <файл>…`.

Сид также хранит и раздаёт текущие подписанные документы канала (`qbl-publish doc`). Сиды прежней версии (002) документы не хранят. Если в канале нужны документы при выключенном ПК издателя, обновите сиды.

## 3. Автозапуск без окна (Планировщик заданий)

Зарегистрируйте задачу на вход текущего пользователя в систему (права администратора не требуются). Для скрытого запуска консольного процесса без мигания окна используется `conhost.exe --headless`:

```powershell
$dir = "$env:LOCALAPPDATA\qbl-seed"

$action = New-ScheduledTaskAction `
    -Execute "conhost.exe" `
    -Argument "--headless `"$dir\qbl-seed.exe`" run --config `"$dir\seed.toml`""

$trigger = New-ScheduledTaskTrigger -AtLogOn -User $env:USERNAME

$settings = New-ScheduledTaskSettingsSet `
    -AllowStartIfOnBatteries `
    -DontStopIfGoingOnBatteries `
    -StartWhenAvailable `
    -ExecutionTimeLimit ([TimeSpan]::Zero) `
    -MultipleInstances IgnoreNew `
    -RestartCount 999 `
    -RestartInterval (New-TimeSpan -Minutes 1)

Register-ScheduledTask -TaskName "qbl-seed" -Action $action -Trigger $trigger -Settings $settings -Force
Start-ScheduledTask -TaskName "qbl-seed"
```

Ключевые параметры:
- `-ExecutionTimeLimit ([TimeSpan]::Zero)` — отключает стандартное ограничение Планировщика в 72 часа;
- `-RestartCount 999 -RestartInterval (New-TimeSpan -Minutes 1)` — перезапуск при аварийном завершении;
- `conhost.exe --headless` — запуск без консольного окна (альтернатива: `powershell.exe -NoProfile -WindowStyle Hidden -Command "& '$dir\qbl-seed.exe' run --config '$dir\seed.toml'"`).

Если нужно запускать задачу через `schtasks` (без настройки числа перезапусков и лимита времени через CLI — их можно донастроить в `taskschd.msc`):

```cmd
schtasks /Create /TN "qbl-seed" /SC ONLOGON /TR "conhost.exe --headless \"%LOCALAPPDATA%\qbl-seed\qbl-seed.exe\" run --config \"%LOCALAPPDATA%\qbl-seed\seed.toml\"" /F
schtasks /Run /TN "qbl-seed"
```

## 4. Проверка состояния

```powershell
& "$env:LOCALAPPDATA\qbl-seed\qbl-seed.exe" status --config "$env:LOCALAPPDATA\qbl-seed\seed.toml"
```

Команда читает файл состояния `<data_dir>\seed-status.json` (обновляется сидом каждые 30 с) и выводит сохранённые версии, подключённых пиров и время последней активности.

## 5. Логи

Журнал пишется в файл из `log_file` в `seed.toml` (или флага `--log-file`), например `%LOCALAPPDATA%\qbl-seed\seed.log`. Ротация — по размеру: `seed.log` и `seed.log.1`, до 2 × 5 МБ.

Формат строк: `<rfc3339> <LEVEL> <message> key=value…` (ключевые события: `release.new`, `release.verified`, `release.pruned`, `release.rejected reason=…`, `peers count=…`, `disk.low needed=… available=…`).

Посмотреть последние строки в PowerShell:

```powershell
Get-Content "$env:LOCALAPPDATA\qbl-seed\seed.log" -Tail 50 -Wait
```

## 6. Обновление бинаря

На Windows запущенный `.exe` заблокирован от перезаписи, поэтому сначала остановите задачу:

```powershell
cargo build --release -p qbl-tools

Stop-ScheduledTask -TaskName "qbl-seed"
# При необходимости убедитесь, что процесс завершился:
# Wait-Process -Name "qbl-seed" -ErrorAction SilentlyContinue

Copy-Item target\release\qbl-seed.exe "$env:LOCALAPPDATA\qbl-seed\" -Force
Start-ScheduledTask -TaskName "qbl-seed"

& "$env:LOCALAPPDATA\qbl-seed\qbl-seed.exe" status --config "$env:LOCALAPPDATA\qbl-seed\seed.toml"
```
