# Implementation Plan: Документы канала и файлы по хешу

**Branch**: `003-channel-docs-blobs` | **Date**: 2026-12-26 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `/specs/003-channel-docs-blobs/spec.md`

## Summary

Канал 002 получает два механизма поверх того же транспорта комнат. **Документы**: в журнал канала попадает только маленький подписанный заголовок `Body::Document { kind, doc: SignedDoc }` (kind, seq, size, BLAKE3 содержимого; тег подписи `"qbl channel doc v1\0"`), а содержимое ≤ 4 МиБ тянется как blob у участников, объявивших документ. Причина: предел gossip 4096 байт, общий с узлами 002 (research R1). На вид в журнале хранится один заголовок; выигрывает больший `seq`, при равном — больший `blake3(payload)`. **Файлы по хешу**: новый вариант `RoomMsg::Announce` (зеркало, текущие документы, набор хешей: 8-байтовые префиксы до 256 хешей или Bloom ≤ 3 КБ) отправляется рядом с неизменным `Presence`. Узлы 002 его не декодируют и пропускают (R3). `fetch_blob` проходит ступени: зеркала → пиры → `fallback_urls` (reqwest), с проверкой BLAKE3 и атомарной выдачей. Раздача — новая ветка в `share.rs::authorize`, только онлайн-участникам канала. `qbl-seed --blobs` и `qbl-publish doc` — тонкие обёртки.

## Technical Context

**Language/Version**: Rust stable 1.100, edition 2024

**Primary Dependencies**: существующие (iroh 1.7.0, iroh-blobs 0.105.0, iroh-gossip 0.103.0, redb 5, ed25519-dalek 3, blake3, postcard, tokio). `reqwest` 0.13 (`rustls`, `stream`) с `webpki-roots` переходит из android-only во все цели `qbl-core`, версия уже в `Cargo.lock`. Новых крейтов нет; Bloom — свой, ~60 строк.

**Storage**: новые таблицы redb `channel_docs`, `channel_blobs`, `channel_pub_docs`; записи 002 (`ChannelRecord` и др.) не меняются. Содержимое документов — в FsStore под тегами `qbl-doc/…`. Файлы зеркала импортируются `TryReference` без копии.

**Testing**: `cargo test`. Unit: формат и подпись `SignedDoc`, правило выбора, `HaveSet`/Bloom и размер `Announce`, фикстуры байтов 002. In-process (`RelayChoice::Disabled`, `MemoryRendezvous`): документы, подделки, издатель офлайн, ступени `fetch_blob` с локальным HTTP-сервером (tokio TcpListener в тесте), mismatch, отмена, декодер 002. Ручной e2e — по [quickstart.md](quickstart.md) с бинарями 002 (`38fda90`).

**Target Platform**: Windows 10/11 x64 (издатель, зеркало, клиент-лаунчер), `aarch64-linux-android` в Termux (сид)

**Project Type**: library (embed API) + CLI в существующем workspace

**Performance Goals**: документ виден онлайн-клиенту ≤ 60 с; 100 МБ с зеркала в LAN ≤ 1 мин; источник найден среди 1000 хешей ≤ 2 интервалов presence

**Constraints**: gossip ≤ 4096 байт на сообщение (общий с 002); кадр room-sync ≤ 8 МиБ; совместимость с узлами 002 в обе стороны; без новых ключей; без CI; RSS сида на телефоне ≤ 100 МБ (переобход папки потоковый, без загрузки файлов в память)

**Scale/Scope**: ≤ 50 участников; ≤ 16 видов документов; документ ≤ 4 МиБ; папка зеркала — сотни–тысячи файлов, единицы ГБ

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

`.specify/memory/constitution.md` не заполнен (шаблон), проектных гейтов нет. Общие принципы 001/002:
- логика в `qbl-core`, тестируется in-process без UI;
- новых крейтов нет, `reqwest` уже в дереве зависимостей;
- форматы 002 не меняются, совместимость закреплена тестами;
- без CI, сборки локальные.

**PASS** (до и после Phase 1).

## Project Structure

### Documentation (this feature)

```text
specs/003-channel-docs-blobs/
├── spec.md
├── plan.md
├── research.md          # R1–R11
├── data-model.md
├── quickstart.md
├── contracts/
│   ├── embed-api.md     # document, fetch_blob, provide, publish_doc, ChannelEvent::Document
│   ├── cli.md           # qbl-publish doc/doc-status/hash, qbl-seed --blobs
│   └── formats.md       # SignedDoc, Body::Document, RoomMsg::Announce, HaveSet
├── checklists/requirements.md
└── tasks.md             # /speckit-tasks
```

### Source Code (repository root)

```text
crates/qbl-core/
├── Cargo.toml                     # reqwest + webpki-roots на всех целях
├── src/
│   ├── channel/
│   │   ├── doc.rs                 # НОВЫЙ: DocV1, SignedDoc, sign/verify, правило выбора, DocState
│   │   ├── announce.rs            # НОВЫЙ: AnnounceV1, HaveSet (Prefixes/Bloom), подгонка под max_content_size
│   │   ├── blob.rs                # НОВЫЙ: fetch_blob (ступени), provide/provide_all/unprovide, переобход папки
│   │   ├── http.rs                # НОВЫЙ: загрузка по fallback_urls с пределом размера и BLAKE3
│   │   ├── mod.rs                 # document(), ChannelEvent::Document (#[non_exhaustive]), ошибки, options.mirror
│   │   └── publish.rs             # publish_doc(), wait_doc_replicated()
│   ├── room/
│   │   ├── event.rs               # Body::Document (индекс 7), validate
│   │   └── mod.rs                 # RoomMsg::Announce (индекс 2), отправка/приём/TTL, admits Document
│   │                              #   (канал: правило выбора; комната: явный отказ), вытеснение заголовка в журнале
│   ├── share.rs                   # authorize: ветка provided-blob'ов канала + проверка online()
│   └── store.rs                   # таблицы channel_docs, channel_blobs, channel_pub_docs; delete_room_event
├── examples/channel_client.rs     # + подкоманды doc, fetch
└── tests/
    ├── channel_docs.rs            # документы: публикация, подделки, seq/tie-break, офлайн-издатель
    ├── channel_blobs.rs           # fetch_blob: зеркало/пир/URL, mismatch, отмена, provide, Bloom
    └── fixtures/v002/             # замороженные байты RoomMsg::Presence, Event(Release) из 38fda90
crates/qbl-tools/src/
├── publish.rs                     # doc, doc-status, hash
└── seed.rs                        # --blobs, blobs в seed.toml, журнал blobs.scan
docs/seed-windows.md               # раздел «Зеркало файлов»
```

**Structure Decision**: всё в существующем модуле `qbl_core::channel` и в `qbl-tools`; новых крейтов нет. Транспорт не пишется заново: документы идут через событие канала + blob-путь, объявления — через gossip-топик канала.

## Phasing (для tasks)

1. **Setup**: `reqwest`/`webpki-roots` на всех целях; фикстуры байтов 002 (снять на `38fda90` до изменения enum'ов).
2. **Foundation** (блокирует всё): `channel/doc.rs` + unit; `Body::Document` + `validate`; явный отказ в комнатах; `RoomMsg::Announce` + `announce.rs` (HaveSet, Bloom, подгонка размера) + unit; таблицы store; тесты совместимости на фикстурах и «декодер 002».
3. **US1 (MVP документов)**: `admits`/`apply` для `Document` в канале, вытеснение в журнале, `DocState` pending/current; тяга содержимого у объявивших (`docs` в `Announce`); раздача содержимого текущих документов (`authorize`); `document()`, `ChannelEvent::Document`; `publish_doc`, `wait_doc_replicated`; `qbl-publish doc/doc-status`; `tests/channel_docs.rs` (подделки, подпись манифеста вместо документа, tie-break в обоих порядках, дубль, офлайн-издатель, > 4 МиБ).
4. **US2 (fetch_blob)**: `blob.rs` ступени + `http.rs`. Первый тест — параллельная запись диапазонов одного raw-blob в FsStore от двух провайдеров; если не работает, последовательный перебор (R5). Отмена, место, атомарность; `channel_client fetch`; `tests/channel_blobs.rs` со всеми прогонами quickstart §2.
5. **US3 (зеркало)**: `provide_all`, кэш хешей `channel_blobs`, переобход 60 с, `mirror` в `Announce`; `qbl-seed --blobs`, `seed.toml blobs`; `qbl-publish hash`; сид 003 хранит и раздаёт документы.
6. **US4 (клиент раздаёт)**: `provide(hashes, dir)`, Bloom > 256, повтор после `Permission`, TTL объявлений.
7. **Polish**: quickstart целиком, включая §3 с бинарями 002; `docs/seed-windows.md` и `docs/seed-termux.md` (`--blobs`); README.

## Risks

| Риск | Влияние | Митигация |
|---|---|---|
| Кадр gossip > 4096 у соседа 002 | рвётся gossip-поток, 002 перестаёт видеть релизы | `Announce` и события подгоняются под `max_content_size()`; документ — заголовок; тест на размер при 256 префиксах и 16 видах |
| Неизвестный `Body` в конце страницы room-sync при `more` | pull 002 зацикливается | в журнале ≤ 1 заголовок на вид, журнал канала ≪ 1000 событий; тест «декодер 002» на странице с `Document` |
| FsStore не принимает параллельные диапазоны одного blob'а | нет «несколько зеркал параллельно» | откат на последовательный перебор с докачкой + гонку соединений (R5); указать в отчёте implement |
| Новичок не в `online()` раздающего | `Permission` при первом запросе | `Presence`/`Announce` и один повтор через 2 с (R4) |
| Сиды 002 не хранят документы | при офлайн-издателе документ недоступен | обновить сиды до 003; в quickstart и доках |
| Ложные объявления от знающего ID | лишние попытки | данные сверяются по хешу, источник помечается плохим |
| Изменение файла в папке зеркала во время раздачи | клиент получает неверные данные | verified streaming отвергает; проверка `(size, mtime)` перед отдачей, пересчёт фоном |
| `reqwest` на всех целях увеличивает бинарь/сборку | +время сборки | уже собирается для pkarr на Android; default-features выключены |
| Новый вариант `ChannelEvent`, поле `ChannelOptions.mirror` | ломается сборка потребителя | `#[non_exhaustive]`, указано в контракте; потребитель пиннит коммит |

## Complexity Tracking

| Решение | Зачем | Почему не проще |
|---|---|---|
| Документ = заголовок + blob | 4 МиБ не проходят gossip 4 КБ и ломают room-sync 002 | документ целиком в событии ломает 002 (R1) |
| Новый `RoomMsg::Announce` рядом с `Presence` | совместимость в обе стороны | расширение `Presence` ломает чтение 002 → 003 |
| Префиксы 8 байт вместо полных хешей | 256 хешей должны влезать в 4 КБ | 256 × 32 = 8 КБ не влезают |
| Свои ступени источников вместо `Shuffled` | приоритет зеркал | загрузчик iroh-blobs не знает приоритетов и не делит raw-blob |
