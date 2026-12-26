# Запуск сида `qbl-seed` в Termux (Android)

Инструкция по настройке постоянного headless-сида канала обновлений на Android-устройстве.

## Требования

- Android 9+ (API 28+), архитектура `aarch64` (`arm64-v8a`).
- На ПК: `adb` для доставки бинаря (и Docker для его сборки).
- Параметры канала (`channel` и `publisher`), полученные командой `qbl-publish channel new`.

## 1. Установка Termux, Termux:Boot и Termux:API

Установите все три приложения **строго из одного источника**: либо все из **F-Droid**, либо все из **GitHub Releases**. Не используйте сборку из Google Play.

> **Почему нельзя смешивать источники:** Termux, Termux:Boot и Termux:API используют общий `sharedUserId` и требуют одинаковой криптографической подписи APK. У F-Droid и GitHub разные ключи подписи: если установить приложения из разных источников, Android не даст поставить дополнения или они не смогут работать вместе с Termux.

После установки:

1. **Один раз откройте приложение Termux:Boot вручную** (достаточно открыть и закрыть). Без первого запуска Android оставит его в состоянии *stopped* и не передаст ему событие загрузки системы после перезагрузки.
2. Откройте Termux и установите CLI-пакет для Termux:API (нужен для `termux-wake-lock`):

```sh
pkg update && pkg install termux-api
```

## Быстрая установка

Разделы 2–4 делает за вас `scripts/termux/install.sh`. На ПК:

```sh
scripts/build-android-seed.sh --push
adb push scripts/termux/qbl-seed-boot.sh scripts/termux/install.sh /sdcard/Download/
adb push seed.toml /sdcard/Download/qbl-seed.toml   # конфиг из раздела 3
```

В Termux (после `termux-setup-storage`): `sh /sdcard/Download/install.sh`. Скрипт ставит бинарь, конфиг и boot-скрипт, запускает сид и печатает `qbl-seed status`. Повторный запуск обновляет бинарь.

## 2. Копирование бинаря `qbl-seed`

На ПК соберите бинарь и отправьте его на устройство:

```sh
scripts/build-android-seed.sh --push
```

Либо отправьте уже собранный файл вручную:

```sh
adb push target/aarch64-linux-android/release/qbl-seed /sdcard/Download/qbl-seed
```

В Termux выдайте доступ к хранилищу и скопируйте бинарь в `~/bin`:

```sh
termux-setup-storage
mkdir -p ~/bin
cp /sdcard/Download/qbl-seed ~/bin/qbl-seed
chmod +x ~/bin/qbl-seed
```

Путь `~/storage/downloads/qbl-seed` ведёт в ту же папку, что и `/sdcard/Download/qbl-seed`. Для удобного вызова `qbl-seed` без полного пути добавьте `export PATH="$HOME/bin:$PATH"` в `~/.bashrc`, затем перезайдите в Termux или выполните `source ~/.bashrc`.

Проверка запуска:

```sh
~/bin/qbl-seed --version
```

## 3. Конфигурация `seed.toml`

Создайте каталог и файл `~/.config/qbl-seed/seed.toml`:

```sh
mkdir -p ~/.config/qbl-seed
```

```toml
channel = "<ID>"
publisher = "qblpk1…"
keep = 3
data_dir = "~/.local/share/qbl-seed"   # по умолчанию
relay = ""                              # пусто = публичные relay n0
log_file = "~/.local/share/qbl-seed/seed.log"
bootstrap = []                          # необязательно: endpoint ID других узлов, если pkarr-rendezvous недоступен
```

- `channel` и `publisher` — значения из вывода `qbl-publish channel new`.
- `keep` — количество последних хранимых версий (по умолчанию `3`).
- `relay` — пустая строка для публичных relay n0 или URL собственного relay.
- `bootstrap` — необязательный список endpoint ID других узлов канала.
- `blobs` — необязательный список папок, файлы которых сид раздаёт по хешу как зеркало (`blobs = ["~/storage/shared/mods"]`, то же — флаг `--blobs`). Папка переобходится раз в 60 с, в журнале — `blobs.scan …`. Подробнее — в [seed-windows.md](seed-windows.md#зеркало-файлов---blobs).

Сид хранит и раздаёт текущие подписанные документы канала. Сиды версии 002 этого не умеют, их нужно обновить.

## 4. Автозапуск (boot-скрипт) и `termux-wake-lock`

На ПК отправьте скрипт в `/sdcard/Download/`:

```sh
adb push scripts/termux/qbl-seed-boot.sh /sdcard/Download/qbl-seed-boot.sh
```

В Termux установите его в `~/.termux/boot/`:

```sh
mkdir -p ~/.termux/boot
cp /sdcard/Download/qbl-seed-boot.sh ~/.termux/boot/qbl-seed-boot.sh
chmod +x ~/.termux/boot/qbl-seed-boot.sh
```

Скрипт:

- вызывает `termux-wake-lock`, чтобы процессор не засыпал при выключенном экране (в шторке уведомлений Android отображается статус Termux `wake lock held`);
- проверяет pidfile и `pgrep`, чтобы не запускать второй экземпляр, если демон или цикл уже активны;
- запускает в фоне через `nohup` цикл `qbl-seed run --config ~/.config/qbl-seed/seed.toml` с перезапуском через 30 с после выхода.

Запустите скрипт сразу без перезагрузки:

```sh
~/.termux/boot/qbl-seed-boot.sh
```

При последующих перезагрузках устройства Termux:Boot выполнит его автоматически.

## 5. Настройки Android для работы в фоне

Точные названия пунктов зависят от прошивки:

- **Оптимизация батареи:** исключите **Termux** и **Termux:Boot** из ограничений (*Настройки → Приложения → Termux → Батарея → Без ограничений*; то же для Termux:Boot).
- **Спящие приложения и фоновые ограничения:** запретите системе усыплять Termux и Termux:Boot. Например, в **Samsung One UI** откройте *Обслуживание устройства → Батарея → Ограничения в фоновом режиме*: убедитесь, что Termux и Termux:Boot нет в списках «Спящие приложения» и «Глубоко спящие приложения», и добавьте их в «Никогда не спящие приложения». На других прошивках Android отключите агрессивную экономию заряда и разрешите автозапуск в фоне.

## 6. Проверка работы

После первого запуска или через 1–2 минуты после перезагрузки устройства:

- В Termux:

  ```sh
  qbl-seed status --config ~/.config/qbl-seed/seed.toml
  ```

  (Если используется `data_dir` по умолчанию, достаточно `qbl-seed status`.) Команда читает `<data_dir>/seed-status.json`, который обновляется каждые 30 с (если старше 90 с — помечается как `stale`), и показывает версии, пиров и время последней активности.

- С ПК через ADB:

  ```sh
  adb shell ps -A | grep qbl-seed
  ```

  В PowerShell:

  ```powershell
  adb shell ps -A | Select-String qbl-seed
  ```

  В выводе должен присутствовать процесс `qbl-seed`.

- В шторке уведомлений Android должно быть активно уведомление Termux с `wake lock`.

## 7. Обновление бинаря

На ПК соберите и отправьте новую версию:

```sh
scripts/build-android-seed.sh --push
```

В Termux остановите текущий процесс `qbl-seed` и замените бинарь — фоновый цикл перезапустит его в течение 30 с:

```sh
pkill -x qbl-seed
sleep 2
cp /sdcard/Download/qbl-seed ~/bin/qbl-seed
chmod +x ~/bin/qbl-seed
```

Через ~30 с проверьте `qbl-seed --version` и `qbl-seed status`. Уже сохранённые релизы продолжат раздаваться без повторного скачивания.

Для полной остановки сида вместе с циклом перезапуска:

```sh
kill "$(cat ~/.local/share/qbl-seed/boot.pid)" && pkill -x qbl-seed
```

## 8. Где лежат логи и данные

- `~/.local/share/qbl-seed/seed.log` — основной журнал `qbl-seed` (ротация по размеру ≤ 2 × 5 МБ; события `release.new`, `release.verified`, `release.pruned`, `release.rejected`, `peers`, `disk.low`, сводка раз в 10 мин).
- `~/.local/share/qbl-seed/boot.log` — stdout/stderr из boot-скрипта (сообщения о перезапусках цикла и ошибки запуска).
- `~/.local/share/qbl-seed/seed-status.json` — файл состояния для команды `qbl-seed status`.
- `~/.local/share/qbl-seed/boot.pid` — PID фонового цикла перезапуска.
- `~/.local/share/qbl-seed/channels/` — кэш скачанных и раздаваемых архивов.

Быстрый просмотр последних записей:

```sh
tail -n 50 ~/.local/share/qbl-seed/seed.log
tail -n 50 ~/.local/share/qbl-seed/boot.log
```
