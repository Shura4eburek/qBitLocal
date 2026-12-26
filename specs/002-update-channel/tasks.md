---
description: "Task list for 002-update-channel"
---

# Tasks: Канал обновлений для внешнего приложения

**Input**: Design documents from `specs/002-update-channel/`

**Prerequisites**: plan.md, spec.md, research.md (R1–R12), data-model.md, contracts/ (embed-api.md, cli.md, formats.md), quickstart.md

**Tests**: включены. Plan и quickstart требуют unit- и in-process тестов (подделки, откат, `Stopped`, lamport, офлайн-издатель, клиент→клиент).

**Organization**: по user stories из spec.md (US1 P1 … US4 P4). Spike S1 идёт сразу после Setup и блокирует всё дальнейшее.

## Format: `[ID] [P?] [Story] Description`

- **[P]**: можно параллельно (разные файлы, нет зависимости от незавершённых задач)
- **[Story]**: US1–US4
- Пути — от корня репозитория. Название и файлы внешнего приложения нигде не упоминать.

---

## Phase 1: Setup

**Purpose**: лицензия, новый крейт, зависимости

- [X] T001 Добавить `LICENSE` (текст MIT, правообладатель — автор репозитория из `git log`) в корень и `license.workspace = true` в `crates/qbl-core/Cargo.toml` (research R12)
- [X] T002 Создать крейт `crates/qbl-tools` (`Cargo.toml`: `version/edition/license.workspace`, зависимости `qbl-core`, `tokio`, `anyhow`, `tracing`, `clap = { version = "4", features = ["derive"] }`, `tracing-subscriber = { features = ["env-filter", "fmt"] }`, `toml`, `serde`; `[[bin]] qbl-publish` → `src/publish.rs`, `[[bin]] qbl-seed` → `src/seed.rs`) и добавить его в `members` корневого `Cargo.toml`; заглушки `main` печатают `--version`
- [X] T003 [P] Добавить `semver = { version = "1", features = ["serde"] }` в `crates/qbl-core/Cargo.toml`, проверить `cargo build -p qbl-core` и `cargo build -p qbl-tools`

---

## Phase 2: Spike S1 — iroh на aarch64-linux-android в Termux (БЛОКИРУЮЩИЙ)

**Purpose**: до логики канала доказать, что узел qbl-core собирается под `aarch64-linux-android`, запускается в Termux на телефоне (adb, устройство уже видно в `adb devices`) и обменивается данными с ПК. Обходы — research R10. Если обход не находится, **остановиться и спросить владельца** (цель `aarch64-unknown-linux-musl` — только с его согласия). Сборки только локально, без GitHub Actions.

- [X] T004 Создать `scripts/android/Dockerfile`: Debian slim + Android NDK r27+ (`ANDROID_NDK_HOME`), rustup stable 1.100 + target `aarch64-linux-android`, `cargo-ndk`, `cmake`, `ninja-build`, `clang`, `perl`; рабочая папка монтируется томом; `CARGO_HOME` вынести в именованный том для кэша
- [X] T005 Создать `scripts/build-android-seed.sh` (тики `@@build` по правилам окружения): собрать образ, затем `cargo ndk -t arm64-v8a --platform 28 build --release -p qbl-tools --bin qbl-seed` внутри контейнера с `AWS_LC_SYS_CMAKE_GENERATOR=Ninja`; артефакт `target/aarch64-linux-android/release/qbl-seed`; при флаге `--push` выполнить `adb push` в `/sdcard/Download/qbl-seed`
- [X] T006 Временный режим spike в `crates/qbl-tools/src/seed.rs`: подкоманда `qbl-seed spike --data-dir D [--invite TEXT] [--relay URL]` — запускает `qbl_core::Node` (`NodeConfig::new(D, D)`), печатает endpoint id, `net_status()` раз в 5 с, при `--invite` вызывает `start_download` в `D/dl` и печатает прогресс из `subscribe()`; завершение по Ctrl-C через `shutdown()`
- [X] T007 Обход TLS для pkarr в `crates/qbl-core/src/rendezvous.rs`: под `#[cfg(target_os = "android")]` в `Rendezvous::pkarr` передать в `pkarr::ClientBuilder::reqwest_client(...)` свой `reqwest::Client` с корнями `webpki-roots` вместо `rustls-platform-verifier` (точный API reqwest 0.13 найти в `~/.cargo/registry/src/*/reqwest-0.13.5`; при необходимости добавить `reqwest` и `webpki-roots` в зависимости только для `cfg(target_os = "android")`); поведение на Windows не меняется
- [X] T008 Собрать `scripts/build-android-seed.sh --push`; если сборка падает (`aws-lc-sys`, линковка), чинить в Dockerfile/env и записывать причины и решения в раздел «S1: результаты» в `specs/002-update-channel/research.md`
- [ ] T009 Запуск на телефоне: через `adb shell` проверить наличие бинаря в `/sdcard/Download`; владелец (или `adb shell input`/Termux:API, если доступно без ручного ввода) копирует его в Termux: `termux-setup-storage; mkdir -p ~/bin; cp ~/storage/downloads/qbl-seed ~/bin/; chmod +x ~/bin/qbl-seed`; запустить `qbl-seed spike --data-dir ~/.local/share/qbl-seed-spike`; если ручной шаг в Termux необходим, подготовить точные команды и спросить владельца
- [X] T010 Проверки S1 (результаты в «S1: результаты» в `specs/002-update-channel/research.md`): (а) связь с n0 relay — `net_status` с relay; (б) с ПК создать раздачу ~60 МБ в GUI/тесте, на телефоне скачать по `--invite`, хеш совпал; (в) тип соединения в одной LAN — «напрямую» (netwatch работает); (г) pkarr publish/resolve без ошибок TLS (T007); (д) RSS процесса ≤ 100 МБ (`adb shell top -n 1 | grep qbl-seed`); (е) 30 мин с выключенным экраном при `termux-wake-lock` — процесс жив
- [X] T011 Итог S1: если все проверки T010 прошли — подкоманду `spike` в `crates/qbl-tools/src/seed.rs` оставить скрытой (`#[command(hide = true)]`) для диагностики, итог записать в `specs/002-update-channel/research.md`; если какая-то не прошла и обход R10 не помог — остановиться, описать проблему и варианты владельцу

**Checkpoint**: узел работает в Termux, обмен с ПК проверен → можно строить канал.

---

## Phase 3: Foundational

**Purpose**: формат манифеста, вид «канал» в машинерии комнат, хранилище. Блокирует все user stories.

- [X] T012 [P] `crates/qbl-core/src/channel/manifest.rs`: `ManifestV1 { channel: [u8;32], version: String, build_id: String, file_name: String, size: u64, blake3: [u8;32], collection_root: [u8;32], notes: String, published_at: u64 }`; пределы — дословно из data-model.md: `version` «валидный semver, ≤ 64 символов», `build_id` «≤ 128 символов», `file_name` «1..255 символов, без `/ \ :` и `..`», `size` «> 0», `notes` «≤ 8000 символов»; `SignedManifest { payload, signature: [u8;64] }`, `payload = 0x01 ‖ postcard(ManifestV1)`, подпись `ed25519(publisher, "qbl channel manifest v1\0" ‖ payload)` (ed25519-dalek), `id() = blake3(payload ‖ signature)`; `verify(&self, channel_topic, &PublisherPub) -> Result<Manifest, Reject>` с `Reject::{Decode, Format, Signature, Channel, Limits}` в порядке contracts/formats.md
- [X] T013 [P] В том же модуле: `PublisherSecret` (файл `publisher.key` — 64 hex + `\n`; `generate()`, `load(path)`, `save_new(path)` с отказом, если файл существует) и `PublisherPub` (текст `qblpk1` + base32-lowercase без паддинга, `parse`/`display`)
- [X] T014 Unit-тесты в `crates/qbl-core/src/channel/manifest.rs`: roundtrip подписи; отказ без подписи/с мусорной подписью (`Signature`); под чужим ключом (`Signature`); с чужим `channel` (`Channel`); каждый предел полей (`Limits`); неизвестная версия формата (`Format`); `qblpk1` roundtrip и отказ на мусоре; `save_new` не перезаписывает существующий файл
- [X] T015 Вид канала в `crates/qbl-core/src/room/id.rs`: `enum Kind { Room, Channel }`; производные с контекстами `"qbl channel v1 topic"`, `"qbl channel v1 key"`, `"qbl channel v1 rendezvous"` для `Kind::Channel` (существующие `CTX_*` комнат не менять); тест, что производные комнаты и канала с одним секретом различаются
- [X] T016 `crates/qbl-core/src/room/event.rs`: вариант `Body::Release { manifest: SignedManifest }` (добавить в конец enum, чтобы не сдвигать postcard-индексы существующих вариантов); `Body::validate` для `Release` — размер `payload ≤ 16 KiB`
- [X] T017 Параметризация `crates/qbl-core/src/room/mod.rs` по `Kind`: `Live` хранит `kind` и `publisher: Option<PublisherPub>`; в `Live::admits`/`ingest` для `Kind::Channel` принимать только `Body::Release`, чей манифест проходит `verify` с ключом канала (лог `release.rejected reason=…` на `debug`), всё прочее — отбрасывать; для `Kind::Room` в `Release` — отказ; `catch_up_start` для канала всегда `None` (полный журнал, research R1); `room_list`/`room_*` API не видят каналы; `SyncBackend::room_by_topic` находит и каналы (ключ challenge — `channel_key`)
- [X] T018 `crates/qbl-core/src/store.rs`: таблица `channels` с `ChannelRecord { id: [u8;16], publisher: [u8;32], role: Client|Seed|Publisher, keep: u8, highest: Option<(String /*semver*/, [u8;32] /*manifest_id*/)>, last_published: Option<String>, joined_at: u64 }`; `put_channel/get_channel/list_channels/delete_channel`; журнал событий канала — существующий `append_room_event` с ключом секрета канала
- [X] T019 Тесты в `crates/qbl-core/src/room/mod.rs` (`mod tests`): событие `Chat`/`Meta`/`FileShared`/`Join` в канале отбрасывается; `Release` с чужой подписью отбрасывается; `Release` в обычной комнате отбрасывается; `catch_up_start` канала = `None` даже при большом lamport

**Checkpoint**: канал как вид комнаты принимает только валидные манифесты.

---

## Phase 4: User Story 1 — публикация и безопасное получение (Priority: P1) 🎯 MVP

**Goal**: издатель публикует архив; клиент через embed API видит версию, качает с прогрессом в `dest`, хеш совпадает; подделки и откат отвергаются.

**Independent Test**: `cargo test -p qbl-core --test channel` (in-process: издатель → клиент, подделки, откат) + quickstart §2, §4 (без телефона: клиент на втором профиле).

### Tests for User Story 1

- [X] T020 [P] [US1] Каркас `crates/qbl-core/tests/channel.rs` на `tests/common/mod.rs`: три узла (`RelayChoice::Disabled`, общий `MemoryRendezvous`, `memory_lookup`, `127.0.0.1:0`), хелпер «издатель с ключом и каналом», архив 2 МБ случайных байт во временной папке
- [X] T021 [US1] Тесты в `crates/qbl-core/tests/channel.rs`: (1) publish → клиент получает `ChannelEvent::NewVersion` и `download` кладёт файл в `dest`, `blake3(dest) == manifest.blake3`; (2) подделки — без подписи, под чужим ключом, с подписью издателя и чужим `channel` — не становятся `latest` и не скачиваются; (3) после `1.1.0` повтор `1.0.0` (в т. ч. переупакованный другим автором с lamport = u64::MAX/2) не меняет `latest`, а следующая публикация `1.1.1` доходит; (4) `Stopped` по `collection_root`, подписанный узлом-ретранслятором, не прекращает раздачу; (5) `DiskFull` через `NodeConfig.free_space`; (6) `refresh(1s)` без участников возвращает `Err(NoSources)` при наличии локальной версии; (7) `cancel` → `Err(Cancelled)`, повторный `download` докачивает; (8) при подмене файла в кэше перед копированием — `HashMismatch`, `dest` не тронут

### Implementation for User Story 1

- [X] T022 [US1] `crates/qbl-core/src/channel/mod.rs`: `ChannelOptions { data_dir, relay: RelayChoice, keep: u8 /*1*/, seed: bool /*true*/, source_timeout: Duration /*120 с*/ }`, `Channel::open(id, publisher_pubkey, opts)` (свой `Node`), `Channel::open_on(&Node, id, pubkey, keep)`; `open` не ждёт сеть (вход в топик и догон в фоне); `ChannelError` и `Manifest` — по contracts/embed-api.md; `pub mod channel` и реэкспорты в `crates/qbl-core/src/lib.rs`
- [X] T023 [US1] В `crates/qbl-core/src/channel/mod.rs`: `latest()` из `ChannelRecord.highest` (монотонно: обновлять только при semver строго больше; при равной версии и другом `manifest_id` — оставить меньший id + `warn`); `subscribe()` → `broadcast` с `NewVersion` (один раз на версию выше `highest`), `Sources { count }`, `ReleaseState`; `sources()`; `refresh(timeout)` — `Err(NoSources)`, если за timeout не ответил ни один участник
- [X] T024 [US1] `crates/qbl-core/src/channel/release.rs`: по манифесту синтезировать `InviteV1 { root_hash: collection_root, name: file_name, total_size: size, file_count: 1, providers: ≤ 4 онлайн-участника (автор события первым), created_at: published_at }` и вызвать `start_download` с target `<data>/channels/<id>/releases/<version>/`; перед стартом проверить метаданные коллекции (1 файл, hash == `blake3`, size == `size`, иначе `reason=collection`); проверка места: том кэша `size − уже скачано`, том `dest` `size`, один том — сумма
- [X] T025 [US1] В `crates/qbl-core/src/channel/release.rs`: постоянная подача участников presence канала в `swarm.add_peers(collection_root, …)` для активных и раздаваемых версий; прогресс `DownloadProgress { version, downloaded, total, bytes_per_sec, sources }` из `CoreEvent` загрузки (≤ 2/с); `cancel` = пауза загрузки + `Err(Cancelled)`; ожидание источников до `source_timeout`, затем `NoSources`
- [X] T026 [US1] В `crates/qbl-core/src/channel/release.rs`: по завершении скопировать файл из кэша в `dest.qbl-part` (та же папка, что `dest`), пересчитать BLAKE3 копии, `std::fs::rename` поверх `dest`; при несовпадении удалить `.qbl-part`, вернуть `HashMismatch`; prune: держать `keep` новейших версий, остальные `remove_download(delete_files = true)`
- [X] T027 [US1] Игнор `Stopped` для раздач канала: в `crates/qbl-core/src/swarm.rs` (`handle`, ветка `Msg::Stopped`) и в `crates/qbl-core/src/download.rs` (обработка `hello::Reply::Stopped`, ~строка 1526) не останавливать раздачу, если `root` принадлежит релизу какого-либо канала (реестр корней каналов в `Inner`)
- [X] T028 [US1] `crates/qbl-core/src/channel/publish.rs`: `publish(node, channel, &PublisherSecret, archive, version, notes, build_id) -> Result<PublishOutcome>` — догнать канал (≤ 30 с); отказ `VersionNotGreater`, если `version <= latest` или `<= last_published`; если та же версия уже есть с тем же `blake3` — вернуть существующий манифест (продолжение раздачи), с другим — `VersionConflict`; иначе `create_share(archive)`, собрать и подписать `ManifestV1`, опубликовать `Body::Release`, записать `last_published`; `wait_replicated(timeout)` — ждать `swarm.have_of(root, peer) == size` от любого другого узла; никогда не вызывать `stop_share`
- [X] T029 [US1] `crates/qbl-tools/src/common.rs`: общие флаги `--data-dir`, `--relay`, `--log-level`, `--json`; логирование `tracing-subscriber` в формате `<rfc3339> <LEVEL> <message> key=value…`; коды выхода `0/1/2/3/4` по contracts/cli.md
- [X] T030 [US1] `crates/qbl-tools/src/publish.rs`: подкоманды `keygen [--out] [--force]` (с `--force` переименовать старый ключ в `.bak-<ts>`), `pubkey`, `channel new`, `publish <archive> --channel --version [--notes|--notes-file] [--build-id] [--key] [--wait-timeout] [--linger]` (печать прогресса отдачи и `replicated: <endpoint>`; Ctrl-C — понятный статус «копии ни у кого нет» с кодом 2), `status --channel` — всё по contracts/cli.md
- [X] T031 [P] [US1] Тесты CLI в `crates/qbl-tools/tests/publish_cli.rs`: `keygen` дважды → второй код 1, файл не изменён; `--force` создаёт `.bak-*`; `publish` с версией ≤ последней → код 3 (in-process узел через `QBL_TEST_*` env или общий хелпер)
- [X] T032 [P] [US1] `crates/qbl-core/examples/channel_client.rs`: аргументы `--channel --publisher --data-dir --dest [--relay] [--verify-only]`; печать событий, `latest`, прогресса; при `NewVersion` — `download` в `--dest`; итог `blake3` в hex
- [X] T033 [P] [US1] `crates/qbl-tools/examples/forge.rs` для quickstart §7: публикует в канал манифест без подписи, под случайным ключом, подписанный `--key` с чужим `channel`, переупакованный старый манифест с огромным lamport и `Stopped` по последней версии

**Checkpoint**: US1 проходит `tests/channel.rs` и quickstart §2, §4 между двумя профилями на ПК — MVP.

---

## Phase 5: User Story 2 — headless-сид на телефоне и ПК (Priority: P2)

**Goal**: `qbl-seed` сам качает и раздаёт N версий, переживает фон и перезагрузку, есть инструкции.

**Independent Test**: тест «издатель офлайн» + quickstart §3, §5, §8 на телефоне.

- [X] T034 [US2] Тест в `crates/qbl-core/tests/channel.rs`: сид (`ChannelRole::Seed`, `keep = 3`) автоматически скачивает новую версию; издатель выключается; клиент скачивает только у сида; после 4-й версии у сида 3 версии, старейшая удалена; после перезапуска узла сида версии раздаются без перекачки (`downloaded_bytes` не растёт)
- [X] T035 [US2] Режим сида в `crates/qbl-core/src/channel/mod.rs`: `ChannelOptions.auto_download: bool` (для сида `true`) — на `NewVersion` вызывать загрузку в кэш без `dest`; при нехватке места — `warn disk.low needed=… available=…`, текущие версии не трогать; при старте поднимать раздачу сохранённых версий
- [X] T036 [US2] `crates/qbl-tools/src/seed.rs`: `run [--config seed.toml] [--channel --publisher] [--keep 3] [--log-file]` — разбор `seed.toml` (`channel`, `publisher`, `keep`, `data_dir` по умолчанию `$HOME/.local/share/qbl-seed`, `relay`, `log_file`, `bootstrap`), флаги перекрывают файл; лог в stderr и файл с ротацией ≤ 2 × 5 МБ; события `release.new/verified/pruned/rejected`, `peers count=…`; сводка раз в 10 минут; SIGTERM/SIGINT/Ctrl-C → `close()`
- [X] T037 [US2] `crates/qbl-tools/src/seed.rs`: файл `<data>/seed-status.json` раз в 30 с (версии, пиры, тип соединений, `updated_at`) и подкоманда `status` (читает файл, `stale`, если `updated_at` старше 90 с); `bootstrap` из `seed.toml` передаётся как дополнительные кандидаты в вход в топик канала
- [X] T038 [P] [US2] `scripts/termux/qbl-seed-boot.sh` (кладётся в `~/.termux/boot/`): `termux-wake-lock`; цикл `while true; do qbl-seed run --config ~/.config/qbl-seed/seed.toml >> лог 2>&1; sleep 30; done` в фоне через `nohup`
- [X] T039 [P] [US2] `docs/seed-termux.md`: установка Termux/Termux:Boot/Termux:API (из одного источника — F-Droid или GitHub, не смешивать), первый запуск Termux:Boot, копирование бинаря (`adb push` → `cp`), `seed.toml`, boot-скрипт, `termux-wake-lock`, исключение из оптимизации батареи и «спящих приложений» One UI, проверка `qbl-seed status`, обновление бинаря
- [X] T040 [P] [US2] `docs/seed-windows.md`: сборка `cargo build --release -p qbl-tools`, `seed.toml`, задача Планировщика заданий «при входе в систему» без окна, проверка `qbl-seed status`
- [ ] T041 [US2] E2E на телефоне (quickstart §3, §5, §8): собрать `scripts/build-android-seed.sh --push`, установить по `docs/seed-termux.md`, перезагрузить телефон (`adb reboot`), через 2 мин проверить, что процесс `qbl-seed` жив (`adb shell ps -A | grep qbl-seed`); опубликовать с ПК, выключить издателя, скачать клиентом с телефона; результаты в `specs/002-update-channel/quickstart.md` (раздел «Прогоны»)

**Checkpoint**: обновление доступно при выключенном ПК издателя.

---

## Phase 6: User Story 3 — клиент раздаёт сам (Priority: P3)

**Goal**: клиент со скачанной версией — источник для других, пока канал открыт.

**Independent Test**: тест клиент→клиент.

- [X] T042 [US3] Тест в `crates/qbl-core/tests/channel.rs`: клиент B скачал версию; издатель и сид закрыты; клиент C скачивает у B; при `ChannelOptions.seed = false` у B — C получает `NoSources`
- [X] T043 [US3] `crates/qbl-core/src/channel/release.rs`: при `seed = true` скачанная версия остаётся в рое, пока `Channel` открыт (`seeding` у `DownloadRecord`); `close()` шлёт `Gone`; при следующем `open` раздача возобновляется из кэша; при `seed = false` — `set_seeding(None)` после завершения

---

## Phase 7: User Story 4 — свой relay (Priority: P4)

**Goal**: все роли работают через relay владельца.

**Independent Test**: quickstart §9.

- [X] T044 [US4] Тестовый флаг `QBL_FORCE_RELAY=1` в `crates/qbl-core/src/net.rs`: запрет прямых путей (только relay) для ручной проверки; не включается по умолчанию; документировать в doc-комментарии
- [X] T045 [US4] Пробросить `--relay URL` из `crates/qbl-tools/src/common.rs` и `relay` из `seed.toml` в `ChannelOptions.relay` (`RelayChoice::custom`) для `qbl-publish` и `qbl-seed`; ошибка разбора URL → код 1
- [ ] T046 [US4] Ручная проверка quickstart §9 со своим `iroh-relay --dev` на ПК: издатель, сид (телефон в той же LAN) и клиент с `--relay`, `QBL_FORCE_RELAY=1`; записать результат в раздел «Прогоны» `specs/002-update-channel/quickstart.md`

---

## Phase 8: Polish & Cross-Cutting

- [X] T047 [P] Раздел «Канал обновлений» в `README.md`: назначение, роли, ссылки на `docs/seed-termux.md`, `docs/seed-windows.md`, contracts/embed-api.md (без названий внешних приложений)
- [ ] T048 Полный прогон `specs/002-update-channel/quickstart.md` §0–§9 на ПК + телефоне, включая SC-002 (≤ 60 с) и SC-007 (60 МБ ≤ 5 мин); результаты в «Прогоны»
- [ ] T049 Прогон 24 ч с выключенным экраном (quickstart §10, SC-006); результат в «Прогоны» `specs/002-update-channel/quickstart.md`
- [X] T050 `cargo clippy --workspace --all-targets` и `cargo test --workspace` зелёные; `grep -rniE` по репозиторию на название внешнего приложения и serial телефона — пусто

---

## Dependencies & Execution Order

- **Setup (T001–T003)** → **Spike S1 (T004–T011)** — блокирует всё. Если S1 не прошёл, работа останавливается до решения владельца.
- **Foundational (T012–T019)** → после S1. T012/T013 параллельно; T015→T016→T017→T019; T018 параллельно T015–T017.
- **US1 (T020–T033)** → после Foundational. Порядок: T020 → T022 → T023 → T024 → T025 → T026 → T027 → T028 → T021 (тесты пишутся рядом и доводятся до зелёного); T029 → T030 → T031; T032, T033 — после T022/T028.
- **US2 (T034–T041)** → после US1 (использует `Channel`, `publish`, CLI common). T038–T040 параллельно с T035–T037.
- **US3 (T042–T043)** → после US1; независим от US2.
- **US4 (T044–T046)** → после US1; T046 после US2 (нужен сид на телефоне).
- **Polish (T047–T050)** → после всех историй.

## Parallel Opportunities

- Setup: T003 параллельно T001/T002.
- Foundational: T012 ∥ T013; T018 ∥ T015–T017.
- US1: T020 ∥ T022 (разные файлы); T031 ∥ T032 ∥ T033 после реализации.
- US2: T038 ∥ T039 ∥ T040.
- US3 и US4 (T044–T045) параллельно друг другу после US1.

```text
# Пример параллели US2:
T038 scripts/termux/qbl-seed-boot.sh
T039 docs/seed-termux.md
T040 docs/seed-windows.md
```

## Implementation Strategy

- **MVP** = Setup + Spike S1 + Foundational + US1: издатель публикует, клиент на втором профиле безопасно получает; подделки и откат отвергнуты. Спайк в MVP — потому что без телефона-сида фича теряет смысл, а риск сборки нужно снять до вложений в логику.
- Затем US2 (сид — главная ценность для пользователей), US3, US4, Polish.
- Задачи выполняются inline, без субагентов на каждую задачу; ревью — один раз в конце (`/code-review`) после `/speckit-converge`.

## Phase 9: Convergence

- [X] T051 Печатать прогресс отдачи в `qbl-publish publish`, пока идёт ожидание первой полной копии: раз в ~2 с строка `upload: <peer> <have>/<size>` по `swarm.have_of` онлайн-участников. Для этого нужен публичный метод `Channel` (например `replication(&Manifest) -> Vec<(EndpointId, u64)>`) в `crates/qbl-core/src/channel/publish.rs`; вызывать его в `crates/qbl-tools/src/publish.rs`. Основание: FR-007, contracts/cli.md «Печатает прогресс отдачи» (partial)
- [X] T052 Утвердить `scripts/termux/install.sh` (установка сида одной командой, его не было в плане) как часть FR-022/SC-008 и упомянуть его в quickstart §3 рядом с `docs/seed-termux.md` (unrequested)
