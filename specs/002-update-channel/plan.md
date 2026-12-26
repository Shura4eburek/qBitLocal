# Implementation Plan: Канал обновлений для внешнего приложения

**Branch**: `002-update-channel` | **Date**: 2026-12-26 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `/specs/002-update-channel/spec.md`

## Summary

Канал — комната из 001 (тот же секрет-ID, gossip, rendezvous, room-sync, presence), в которой принимается одно тело события: `Release(SignedManifest)`. Манифест подписан отдельным ed25519-ключом издателя и привязан к каналу. Архив публикуется как раздача из одного файла и качается существующим download/swarm с докачкой, verified streaming и раздачей частично скачанного. «Последняя версия» определяется максимумом semver и никогда не откатывается. Скачанное лежит в кэше канала и раздаётся оттуда, внешнему приложению отдаётся атомарная копия после сверки BLAKE3. Новый модуль `qbl_core::channel` (embed API) и новый крейт `qbl-tools` с бинарями `qbl-publish` и `qbl-seed`. Главный технический риск — сборка и работа iroh на `aarch64-linux-android` в Termux, поэтому он проверяется spike'ом первым делом.

## Technical Context

**Language/Version**: Rust stable 1.100, edition 2024

**Primary Dependencies**: существующие (iroh 1.7.0, iroh-blobs 0.105.0, iroh-gossip 0.103.0, pkarr 9, redb 5, ed25519-dalek 3, blake3, postcard, tokio); новые: `semver` (qbl-core), `clap` 4 (derive), `tracing-subscriber`, `toml` (qbl-tools)

**Storage**: redb `state.redb` (новая таблица `channels`), FsStore загрузок, кэш `<data>/channels/<id>/releases/<version>/`, `publisher.key`, `seed.toml`, `seed-status.json`

**Testing**: `cargo test` — unit (формат, подпись, semver, откат), in-process интеграция на localhost (`RelayChoice::Disabled`, `MemoryRendezvous`) для трёх ролей и подделок; ручной e2e по [quickstart.md](quickstart.md) на ПК + телефоне

**Target Platform**: Windows 10/11 x64 (издатель, сид, клиент); `aarch64-linux-android` API 24+ в Termux (сид)

**Project Type**: library (embed API) + 2 CLI-бинаря в существующем Cargo workspace

**Performance Goals**: новая версия видна онлайн-клиенту ≤ 60 с; 60 МБ с телефона ≤ 5 мин при прямом соединении

**Constraints**: сид на телефоне с 2,8 ГБ ОЗУ — RSS ≤ 100 МБ, в простое CPU не держит телефон бодрствующим сверх wake-lock; без CI (сборки локально, Android — через Docker + NDK); без названия и файлов внешнего приложения в репозитории

**Scale/Scope**: 2–3 клиента, 2 сида, 1 издатель; архив ~60 МБ; ≤ 50 участников канала; кэш сида 3 версии (~180 МБ)

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

`.specify/memory/constitution.md` не заполнен (шаблон), проектных гейтов нет. Применены те же общие принципы, что в 001:
- вся логика в `qbl-core`, тестируется без UI и сети (in-process);
- новые зависимости минимальны и обоснованы: `semver` — порядок версий; `clap`, `toml`, `tracing-subscriber` — только в бинарях;
- без CI, сборки локальные.

**PASS** (до и после Phase 1).

## Project Structure

### Documentation (this feature)

```text
specs/002-update-channel/
├── spec.md
├── plan.md
├── research.md          # R1–R12
├── data-model.md
├── quickstart.md
├── contracts/
│   ├── embed-api.md     # qbl_core::channel
│   ├── cli.md           # qbl-publish, qbl-seed
│   └── formats.md       # SignedManifest, событие канала, ключи
├── checklists/requirements.md
└── tasks.md             # /speckit-tasks
```

### Source Code (repository root)

```text
Cargo.toml                         # + crates/qbl-tools в members, license наследуется
LICENSE                            # MIT (R12)
crates/qbl-core/
├── src/
│   ├── channel/
│   │   ├── mod.rs                 # Channel, ChannelOptions, open/open_on, latest/refresh/subscribe, close
│   │   ├── manifest.rs            # ManifestV1, SignedManifest, sign/verify, PublisherKey (qblpk1)
│   │   ├── release.rs             # кэш версий, download → dest (.qbl-part + rename), prune keep
│   │   └── publish.rs             # API издателя: publish(), wait_replicated() — используется qbl-publish
│   ├── room/                      # параметризация по виду (Room | Channel): контексты ключей,
│   │                              #   фильтр тел событий, таблица записи; поведение комнат не меняется
│   ├── store.rs                   # + таблица channels
│   └── lib.rs                     # pub mod channel
├── examples/channel_client.rs     # тестовый клиент для quickstart
└── tests/channel.rs               # издатель→сид→клиент, издатель офлайн, клиент→клиент, подделки, откат
crates/qbl-tools/
├── Cargo.toml                     # [[bin]] qbl-publish, qbl-seed
└── src/
    ├── common.rs                  # флаги, логирование, коды выхода
    ├── publish.rs                 # main qbl-publish
    └── seed.rs                    # main qbl-seed, seed.toml, status-файл, сводки
scripts/
├── build-android-seed.sh          # Docker + NDK + cargo-ndk → aarch64-linux-android
└── android/Dockerfile             # образ сборки (NDK r27+, rust target, cmake, ninja)
docs/
├── seed-termux.md                 # установка, wake-lock, батарея, Termux:Boot, обновление бинаря
└── seed-windows.md                # Планировщик заданий
```

**Structure Decision**: embed API — модуль в `qbl-core`, его встраивает внешнее приложение. Бинари вынесены в отдельный крейт `qbl-tools`, чтобы `clap`, `toml` и `tracing-subscriber` не попали в зависимости библиотеки и Tauri-приложения qBitLocal. Транспорт канала не пишется заново: используется код комнат (R1).

## Phasing (для tasks)

0. **Spike S1 (блокирующий)**: Docker-образ с NDK, сборка минимального `qbl-seed` (запуск узла + загрузка blob'а по invite) под `aarch64-linux-android`, запуск в Termux. Нужно проверить: сборку `aws-lc-sys`, pkarr через свой reqwest-клиент на webpki-roots, связь через n0 relay, netwatch и прямое соединение в LAN. Обходы — research R10. Результат записывается в research.md; если что-то не решается, остановиться и спросить.
1. **Setup**: `LICENSE`, `license.workspace`, крейт `qbl-tools`, зависимости.
2. **Foundation**: `channel/manifest.rs` (формат, подпись, проверки, `qblpk1`) с unit-тестами; параметризация `room/` по виду, таблица `channels`.
3. **US1 (MVP)**: `Channel` (open/latest/refresh/subscribe/download/cancel), `release.rs` (кэш, атомарный dest), `publish.rs`; `qbl-publish keygen/channel new/publish/status`; `tests/channel.rs` (публикация → клиент, подделки, откат, игнор `Stopped`, отравление lamport, hash mismatch, DiskFull, `refresh` → `NoSources` при наличии локальной версии); `examples/channel_client.rs`.
4. **US2**: `qbl-seed run/status`, `seed.toml`, авто-скачивание, prune `keep`, восстановление после рестарта, сводки и status-файл; тест «издатель офлайн»; `docs/seed-termux.md`, `docs/seed-windows.md`, boot-скрипт; e2e на телефоне.
5. **US3**: раздача скачанного клиентом (`seed: true`), тест клиент→клиент.
6. **US4**: `--relay` / `ChannelOptions.relay` у всех ролей; ручная проверка со своим `iroh-relay`.
7. **Polish**: quickstart целиком на ПК + телефоне, 24-часовой прогон, README-раздел «Канал обновлений».

## Risks

| Риск | Влияние | Митигация |
|---|---|---|
| `rustls-platform-verifier` (через reqwest в pkarr) на Android требует JVM | pkarr-rendezvous сида не работает | свой `reqwest::Client` с webpki-roots через `pkarr::ClientBuilder::reqwest_client` под `cfg(android)`; иначе `bootstrap` из `seed.toml`. TLS relay iroh уже на webpki-roots |
| `Stopped` или lamport-отравление от знающего ID | сиды прекращают раздачу или не видят новых релизов | `Stopped` в канале игнорируется, догон всегда с начала (R1, R3); тесты |
| `aws-lc-sys` при кросс-сборке | сборка не проходит | Docker-образ с cmake/ninja/NDK clang; иначе rustls на `ring` для pkarr |
| DNS/netwatch в Termux | нет резолва или обнаружения интерфейсов | у iroh-dns есть встроенные fallback-nameserver'ы; netwatch проверяется в S1 |
| Android/One UI убивает фон | сид пропадает | wake-lock, whitelist батареи (у телефона уже есть), запрет «спящих приложений», цикл перезапуска в boot-скрипте; прогон 24 ч |
| Внешнее приложение удаляет или меняет `dest` | раздача ломается | раздача из кэша канала, в `dest` — копия (R5) |
| Повтор старого или подделанного манифеста знающим ID | откат или подмена | подпись + привязка к каналу + монотонный `highest` (R2, R4) |
| Мусор в канале от знающего ID | нагрузка, помехи | отбрасывание до записи, лимиты размеров; остаточный риск помех принят в spec |
| Сид единственный и в офлайне | клиент не скачает | `qbl-publish` ждёт реплику; второй сид на Windows; клиенты раздают |

## Complexity Tracking

| Решение | Зачем | Почему не проще |
|---|---|---|
| Отдельный крейт `qbl-tools` | CLI-зависимости не попадают в библиотеку и Tauri | бинари внутри `qbl-core` тянут clap/toml в embed |
| Кэш + копия в `dest` вместо скачивания прямо в `dest` | раздача не ломается от действий внешнего приложения | прямой `dest` + TryReference ломает раздачу при распаковке/удалении |
| Docker-сборка под Android | воспроизводимая сборка с NDK без установки в Windows | нативно в Termux — 2,8 ГБ ОЗУ, OOM; CI запрещён |
