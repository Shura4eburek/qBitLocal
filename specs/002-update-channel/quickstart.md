# Quickstart: проверка канала обновлений

Сценарии проверки готовой фичи. Роли: **ПК-И** — издатель (Windows), **Тел** — сид (Termux), **ПК-К** — клиент (второй ПК или второй профиль `QBL_PROFILE` на том же ПК). Тестовый клиент — пример `crates/qbl-core/examples/channel_client.rs` (печатает события, качает в `dest`).

## 0. Автотесты (локально)

```bash
cargo test -p qbl-core channel          # unit: подпись, канал, пределы, semver, откат
cargo test -p qbl-core --test channel   # in-process: издатель → сид → клиент; подделки; клиент→клиент
cargo test -p qbl-tools                 # CLI: keygen без перезаписи, отказ при невозрастающей версии
```
Ожидается: всё зелёное, включая тесты подделок (SC-003) и сценарий «издатель офлайн» (SC-004).

## 1. Сборка

```bash
cargo build --release -p qbl-tools                      # Windows: qbl-publish.exe, qbl-seed.exe
scripts/build-android-seed.sh                           # Docker + NDK → target/aarch64-linux-android/release/qbl-seed
adb push target/aarch64-linux-android/release/qbl-seed /sdcard/Download/
```
В Termux: `termux-setup-storage; mkdir -p ~/bin; cp ~/storage/downloads/qbl-seed ~/bin/; chmod +x ~/bin/qbl-seed; qbl-seed --version`.

## 2. Ключ и канал (ПК-И)

```bash
qbl-publish keygen --out publisher.key        # печатает qblpk1…
qbl-publish keygen --out publisher.key        # → код 1, ключ не перезаписан
qbl-publish channel new --key publisher.key   # печатает channel/publisher
```

## 3. Сид (Тел) — по docs/seed-termux.md

`seed.toml` с channel/publisher, boot-скрипт, `termux-wake-lock` — быстрее всего одной командой `scripts/termux/install.sh` (раздел «Быстрая установка» в docs/seed-termux.md). Затем перезагрузить телефон и через 2 минуты выполнить `qbl-seed status` → `running`, `versions: []`.

## 4. Публикация → сид → клиент (SC-001, SC-002)

1. ПК-К: запустить `channel_client` с ID и ключом и оставить работать.
2. ПК-И: `qbl-publish publish build.zip --channel <ID> --version 1.0.0 --notes "test"` → ждать `replicated: <endpoint телефона>`. Засечь время.
3. ПК-К: событие `NewVersion 1.0.0` должно прийти ≤ 60 с после публикации. Скачивание с прогрессом, файл в `dest`, `blake3` совпадает с `b3sum build.zip`.

## 5. Издатель офлайн (SC-004, SC-007)

Выключить сеть на ПК-И. Удалить кэш ПК-К. Запустить клиент заново. Ожидается: скачивание с телефона, ≤ 5 мин на 60 МБ в домашней сети, тип соединения «напрямую».

## 6. Клиент→клиент (SC-005)

Телефон в авиарежим, ПК-И офлайн. Второй клиент (ПК-К2 или второй профиль) скачивает у ПК-К.

## 7. Подделки (SC-003)

Сначала опубликовать `1.1.0` (как в шаге 4). Затем `cargo run -p qbl-tools --example forge -- --channel <ID> --key publisher.key` публикует в канал: манифест без подписи, манифест под другим ключом, манифест, подписанный ключом издателя с чужим `channel`, переупакованный `1.0.0` с огромным lamport, `Stopped` по раздаче `1.1.0`. Ожидается: у клиента и у сида `latest == 1.1.0`, скачиваний по подделкам нет, в логе сида есть `release.rejected` с `reason=decode|signature|channel`. После повтора `1.0.0` новый релиз по-прежнему доходит (опубликовать `1.1.1` и увидеть его), а `1.1.0` продолжает раздаваться после `Stopped`.

## 8. Ротация версий у сида

Опубликовать 1.2.0 и 1.3.0. Ожидается: у сида `versions: [1.1.1, 1.2.0, 1.3.0]`, а более старые удалены (`release.pruned`).

## 9. Свой relay (US4)

Поднять `iroh-relay --dev` на ПК-И и запустить все роли с `--relay http://<ip>:3340` и запретом прямых соединений (тестовый флаг `QBL_FORCE_RELAY=1`). Ожидается: передача идёт, в статусе тип соединения «relay» с указанным адресом.

## 10. Фон 24 ч (SC-006)

Телефон с выключенным экраном на сутки. Каждые несколько часов клиент делает `refresh` + проверочное скачивание (`--verify-only`). Все попытки должны быть успешными, и в логе сида не должно быть перезапусков, кроме перезагрузки.

## Прогоны

- 2026-12-26, временный сид на ПК вместо телефона (публичные relay n0, pkarr). Архив 20 МБ: `replicated` через 4 с. Издатель выключен, `channel_client --verify-only` с отдельным `data_dir`: `NewVersion 1.0.0`, источник один (сид), `Verified`, blake3 совпал, код 0. SC-004 на ПК пройден; на телефоне ещё не проверено (T041).
