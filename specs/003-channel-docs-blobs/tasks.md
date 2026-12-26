---
description: "Task list for 003-channel-docs-blobs"
---

# Tasks: Документы канала и файлы по хешу

**Input**: Design documents from `specs/003-channel-docs-blobs/`

**Prerequisites**: plan.md, spec.md, research.md (R1–R11), data-model.md, contracts/ (embed-api.md, formats.md, cli.md), quickstart.md

**Tests**: включены. Plan и quickstart требуют unit- и in-process тестов: подделки документов, правило выбора, ступени источников, mismatch, совместимость с 002.

**Organization**: по user stories из spec.md: US1 документы (P1), US2 fetch_blob (P1), US3 зеркало (P2), US4 клиент раздаёт (P3).

## Format: `[ID] [P?] [Story] Description`

- **[P]**: можно параллельно (разные файлы, нет зависимости от незавершённых задач)
- **[Story]**: US1–US4
- Пути — от корня репозитория. Название и файлы внешнего приложения нигде не упоминать.
- Неизменяемые ограничения: `RoomMsg::Presence` и форматы 002 — байт-в-байт; записи redb 002 (`ChannelRecord` и др.) не меняются; предел gossip 4096 не поднимать; параллельной загрузки одного файла с нескольких источников нет (решение владельца).

---

## Phase 1: Setup

- [X] T001 В `crates/qbl-core/Cargo.toml` перенести `reqwest = { version = "0.13", default-features = false, features = ["rustls", "stream"] }`, `rustls` и `webpki-roots = "1"` из `[target.'cfg(target_os = "android")'.dependencies]` в общие `[dependencies]` (Android-обход pkarr в `rendezvous.rs` остаётся под `cfg`); `cargo build -p qbl-core` и `cargo build -p qbl-tools` зелёные
- [X] T002 Снять фикстуры байтов 002 до изменения enum'ов: временный тест в `crates/qbl-core/src/room/mod.rs` пишет `seal`-незашифрованный `postcard(RoomMsg::Presence { endpoint_id: [7;32], nickname: "seed" })` и `postcard(RoomMsg::Event(SignedEvent))` с `Body::Release` (детерминированные ключи `SecretKey::from_bytes(&[1;32])`, `PublisherSecret` из `[2;32]`, фиксированные поля манифеста) в `crates/qbl-core/tests/fixtures/v002/presence.bin` и `release_event.bin`; затем заменить временный тест постоянным `fixtures_v002_roundtrip`, который декодирует файлы и кодирует обратно байт-в-байт

---

## Phase 2: Foundational (блокирует все истории)

**Purpose**: формат документа, новый вариант `Body`, `RoomMsg::Announce`, хранилище, реестр раздаваемых blob'ов, базовая загрузка raw-blob у заданных источников.

- [X] T003 [P] `crates/qbl-core/src/channel/doc.rs`: `DocV1 { channel: [u8;32], kind: String, seq: u64, size: u64, blake3: [u8;32] }` (без меток времени); пределы дословно из data-model.md: `kind` «1..=32, `[a-z0-9._-]`», `size` «≤ 4 194 304»; `SignedDoc { payload: Vec<u8>, signature: Vec<u8> }`, `payload = 0x01 ‖ postcard(DocV1)`, подпись `ed25519(publisher, "qbl channel doc v1\0" ‖ payload)` через `PublisherSecret`/`PublisherPub` из `channel/manifest.rs`; `body() = blake3(payload)`, `id() = blake3(payload ‖ signature)`; `verify(&self, topic, &PublisherPub, outer_kind) -> Result<DocV1, DocReject>` с `DocReject::{Decode, Format, Signature, Channel, Kind, Limits}` в порядке contracts/formats.md; `fn better(a: (u64,[u8;32]), b: (u64,[u8;32])) -> bool` — лексикографически `(seq, body)`
- [X] T004 Unit-тесты в `crates/qbl-core/src/channel/doc.rs`: roundtrip; чужой ключ; другой канал; внешний `kind` ≠ подписанного; `kind` с заглавной/пробелом/33 символа; `size` 4 194 305; неизвестный формат; **подпись манифеста (`"qbl channel manifest v1\0"`) над тем же payload не проходит как подпись документа**; `better`: больший seq, равный seq и больший body, равный payload → не лучше
- [X] T005 `crates/qbl-core/src/room/event.rs`: вариант `Body::Document { kind: String, doc: crate::channel::doc::SignedDoc }` строго **последним** (после `Release`, индекс 7); `validate`: `payload.len() ≤ 256`, `signature.len() == 64`, `kind` ≤ 32 символов; в `crates/qbl-core/src/room/mod.rs` `Live::admits` для обычной комнаты явно `Body::Document { .. } => false` (не через `_ => true`), в `apply` — ветка без эффекта
- [X] T006 [P] `crates/qbl-core/src/channel/announce.rs`: `AnnounceV1 { endpoint_id: [u8;32], mirror: bool, docs: Vec<DocRef>, have: HaveSet }`, `DocRef { kind: String, seq: u64, body: [u8;32], content: [u8;32] }`, `enum HaveSet { Prefixes(Vec<[u8;8]>), Bloom { k: u8, bits: Vec<u8> } }` (порядок вариантов как в contracts/formats.md); `HaveSet::build(&[Hash])`: ≤ 256 → `Prefixes` (первые 8 байт), иначе Bloom `m = min(10·n, 24 576)` бит, `k = clamp(round(m/n·ln2), 1, 8)`, индексы `u32_le(hash[4j..4j+4]) mod m`; `contains(&Hash)`; `fit(max_bytes)` ужимает Bloom (делит `m` пополам), `docs` не урезает; пределы: `docs` «≤ 16», Bloom «≤ 3072 байт»
- [X] T007 Unit-тесты в `crates/qbl-core/src/channel/announce.rs`: 256 хешей → `Prefixes`, 257 → `Bloom`; все вставленные `contains`; доля ложных при 1000 хешах ≤ 2 % на 10 000 случайных; `seal(postcard(RoomMsg::Announce))` с 256 префиксами и 16 `DocRef` (kind 32 символа) ≤ 4056 − накладные шифрования (`room/crypto.rs`); с 5000 хешей после `fit` ≤ того же предела
- [X] T008 `crates/qbl-core/src/room/mod.rs`: вариант `RoomMsg::Announce(AnnounceV1)` строго **последним** (индекс 2); `Live.announces: HashMap<EndpointId, (AnnounceV1, Instant)>` с истечением по `PRESENCE_TTL` в тике; `send_announce(secret)` после каждого `send_presence` (тик 60 с, `NeighborUp`) и по запросу `announce_now(secret)`; источник содержимого `AnnounceV1` — колбэк/состояние канала (`ChannelLive.local_announce: Arc<Mutex<AnnounceV1>>`); приём: объявление не подписано (ложные объявления безвредны — данные сверяются по хешу, research R11), принимать как есть, игнорировать `endpoint_id == me`; перед отправкой — `fit(sender.max_content_size() − накладные)`; публичные `pub(crate) fn announces(&RoomSecret) -> Vec<(EndpointId, AnnounceV1)>` и `fn online_of(&RoomSecret) -> Vec<EndpointId>`
- [X] T009 Тесты совместимости в `crates/qbl-core/src/room/mod.rs` (`#[cfg(test)] mod compat_v002`): фикстуры T002 по-прежнему roundtrip байт-в-байт; копия enum'ов 002 (`RoomMsgV002 { Event, Presence }`, `BodyV002` без `Document`) в тесте: `postcard::from_bytes::<RoomMsgV002>` на `Announce` → `Err`, на `Event` с `Body::Document` → `Ok(Event)`, но `UnsignedV002` из payload → `Err`; без паник
- [X] T010 [P] `crates/qbl-core/src/store.rs`: новые таблицы (существующие не трогать) — `channel_docs` (ключ `[u8;16] ‖ kind`, значение `DocState { current: Option<SignedDoc>, pending: Option<SignedDoc> }`), `channel_blobs` (ключ `blake3(path)`, значение `{ channel: [u8;16], path: String, size: u64, mtime: u64, hash: [u8;32] }`), `channel_pub_docs` (ключ `[u8;16] ‖ kind`, значение `u64`); CRUD-методы; `delete_room_event(room, key)`; тест: база, созданная до таблиц (открыть `Store` из фикстуры-папки 002 или создать без них), открывается и читает `ChannelRecord`
- [X] T011 `crates/qbl-core/src/share.rs`: реестр `provided: HashMap<Hash, ProvidedBlob { channels: HashSet<[u8;16]>, source: File { path, size, mtime } | Doc }>` с `pub(crate) fn provide_blob/unprovide_blob`; в `authorize` третья ветка после shares/members/partial: хеш в `provided` и пир соединения ∈ `online` хотя бы одного из `channels` (через callback `Fn(&[u8;16], &EndpointId) -> bool`, который ставит `room/mod.rs`) → `Serve` с теми же лимитами `max_peers_per_share` и ограничением скорости; для `File` — проверка `(size, mtime)` раз в `RECHECK_EVERY` (как `check_stamps`), несовпадение → `unprovide_blob` + `Denied`; иначе `Denied` (`AbortReason::Permission`)
- [X] T012 `crates/qbl-core/src/channel/blob.rs` (внутреннее ядро): `async fn fetch_raw(&self, hash, size, sources: &[EndpointId], token, on_progress) -> Result<(), FetchErr>` — по очереди по `sources`: `Get(blob)` в FsStore через `store.remote()`/downloader **без** `Shuffled` и без split, следующий источник продолжает с уже полученного (локальные диапазоны учитываются); тайм-аут простоя источника 30 с → следующий; `Permission` → `announce_now` и один повтор этого источника через 2 с; проверка `size` по первому ответу (несовпадение → источник плохой); итог: `Ok` при полном blob'е в FsStore, иначе `FetchErr::{NoSources, Mismatch, Cancelled}`; `export_atomic(hash, dest)` → `dest.qbl-part` в папке назначения, пересчёт BLAKE3, `rename`; удаление временных файлов при любой ошибке

**Checkpoint**: форматы, объявления, хранение и базовая передача blob'ов готовы; совместимость с 002 закреплена тестами.

---

## Phase 3: User Story 1 — подписанные документы (Priority: P1) 🎯 MVP

**Goal**: издатель публикует документ, клиент получает текущий документ вида и событие; подделки, откат и tie-break по правилам.

**Independent Test**: quickstart §1; `cargo test -p qbl-core --test channel_docs`.

- [X] T013 [US1] `crates/qbl-core/src/room/mod.rs`: в канале `Live::admits` для `Body::Document { kind, doc }` — `doc.verify(topic, publisher, kind)`; отказ с логом `doc.rejected reason=<…>`; дубль по `doc.id()` (множество `seen_docs`); принимать, только если `(seq, body)` лучше и `current`, и `pending` этого вида (состояние из `ChannelLive.docs`); `ingest` для принятого `Document` пересылает `SignedDoc` в канал (`mpsc` как `releases`) и не шлёт `CoreEvent::RoomEvent`
- [X] T014 [US1] `crates/qbl-core/src/channel/mod.rs` + новый `crates/qbl-core/src/channel/docs.rs`: `DocState` по видам (загрузка из `channel_docs` при `open`); на новый заголовок → `pending = H`, сохранить, запустить загрузку содержимого: источники — участники, чей `Announce.docs` содержит `DocRef { kind, seq, body }`, плюс автор события; `fetch_raw(blake3, size, …)`; успех → `current = pending`, `pending = None`, тег FsStore `qbl-doc/<channel hex>/<kind>` (старый тег снять), `provide_blob(Doc)`, удалить из журнала событие вытесненного заголовка (`delete_room_event`), `ChannelEvent::Document { kind }`, `announce_now`; неудача → `pending` остаётся, повтор при новом `Announce` с этим `DocRef` или через 60 с; лог `doc.new kind=… seq=…` / `doc.fetch.failed`
- [X] T015 [US1] `crates/qbl-core/src/channel/mod.rs`: `#[non_exhaustive]` на `ChannelEvent`, вариант `Document { kind: String }`; `pub fn document(&self, kind) -> Option<Vec<u8>>` — синхронный, поэтому содержимое `current` держится в памяти (`Arc<[u8]>`): заполняется после загрузки и при `open` из FsStore; `document_seq(kind)`; `local_announce.docs` = `DocRef` всех `current`; `pub use iroh_blobs::Hash`; ошибки `DocTooLarge { size }`, `SeqNotGreater { kind, seq, latest }`, `InvalidKind`
- [X] T016 [US1] `crates/qbl-core/src/channel/publish.rs`: `publish_doc(&self, key, kind, content, seq: Option<u64>) -> ChannelResult<DocOutcome>` — проверки `kind`, `content.len() ≤ 4 194 304`; `latest = max(current/pending канала, channel_pub_docs)`; `seq = None` → `latest + 1`; явный `seq < latest` → `SeqNotGreater`; `seq == latest` при другом содержимом → `SeqNotGreater`, при том же → `Ok` без нового события; импорт содержимого в FsStore (тег), подпись `SignedDoc`, событие `Body::Document` (gossip + журнал), `current` у себя сразу, запись `channel_pub_docs`, `announce_now`; `wait_doc_replicated(kind, seq, timeout)` — ждёт `Announce` другого участника с `DocRef { kind, seq, body }`
- [X] T017 [US1] `crates/qbl-tools/src/publish.rs`: подкоманды `doc <kind> <file> --channel ID [--key] [--seq N] [--wait-timeout DUR] [--linger]` (догон канала до 30 с через `refresh`; без канала и без `channel_pub_docs` и без `--seq` → код 1; ошибки → коды по contracts/cli.md; файл > 4 МиБ → код 3 и подсказка «положите файл в qbl-seed --blobs и сошлитесь на его хеш из документа»; печать `doc: <kind> seq=<N> blake3=<hex>` и `replicated: <endpoint>`) и `doc-status --channel ID` (виды, текущий seq, у скольких онлайн-участников есть по `Announce.docs`)
- [X] T018 [US1] `crates/qbl-tools/src/seed.rs`: сид 003 открывает канал как раньше; документы хранятся и раздаются автоматически (T014); в сводку раз в 10 мин добавить `docs=<kind:seq,…>`
- [X] T019 [US1] `crates/qbl-core/tests/channel_docs.rs` (in-process, `RelayChoice::Disabled`, `MemoryRendezvous`): издатель→клиент (событие и содержимое); seq 1 → 2; повтор seq 1 → без события; документ под чужим ключом, из другого канала, с подписью манифеста → отвергнуты; два документа с равным seq и разным содержимым, доставленные в **обоих порядках** двум клиентам → у обоих один и тот же (больший `body`); точный дубль → без события; издатель офлайн → новый клиент получает документ от сида; 4 МиБ проходит, 4 МиБ + 1 → `DocTooLarge`; после перезапуска клиента `document()` возвращает сохранённый; журнал канала содержит ≤ 1 событие `Document` на вид
- [X] T020 [US1] `crates/qbl-core/examples/channel_client.rs`: подкоманда `doc --kind K` — печатает `seq` и содержимое (или «нет документа»), затем события `Document` до Ctrl-C

**Checkpoint**: MVP — документы работают и проверены; узлы 002 не затронуты (T009).

---

## Phase 4: User Story 2 — fetch_blob: зеркало → пиры → ссылка (Priority: P1)

**Goal**: клиент скачивает файл по хешу из лучшего доступного источника с проверкой и атомарной выдачей.

**Independent Test**: quickstart §2, прогоны а–г; `cargo test -p qbl-core --test channel_blobs`.

- [X] T021 [P] [US2] `crates/qbl-core/src/channel/http.rs`: `async fn fetch_url(url, size, hash, part_path, token, on_progress) -> Result<(), UrlErr>` на `reqwest` (`connect_timeout` 15 с, тайм-аут простоя 30 с, ≤ 5 перенаправлений, схемы только `https`/`http`); поток в `part_path` с инкрементальным BLAKE3; байтов больше `size` → обрыв `UrlErr::Mismatch`; меньше или хеш не тот → `Mismatch`; сеть/HTTP-статус → `UrlErr::Failed`; файл удаляется при любой ошибке
- [X] T022 [US2] `crates/qbl-core/src/channel/blob.rs`: `pub async fn fetch_blob(&self, hash, size, dest, progress, fallback_urls) -> ChannelResult<PathBuf>`: (1) `dest` совпадает по размеру и BLAKE3 → `Ok` (`BlobSource::Local`); blob целиком в FsStore → `export_atomic`; (2) проверка места `size + 10 %` (`fs4`) → `DiskFull`; (3) зеркала: `announces` с `mirror && have.contains(hash)`, свежие первыми → `fetch_raw`; (4) пиры: остальные с `have.contains(hash)` → `fetch_raw` (докачка с уже полученного); (5) `fallback_urls` по порядку → `fetch_url` в `dest.qbl-part`, затем `rename`; итог `HashMismatch`, если хоть один источник отдал неверные данные, иначе `NoSources`; лог `blob.fetch hash=… source=…` / `blob.mismatch`; после экспорта удалить blob из FsStore, если его нет в `provided`
- [X] T023 [US2] `crates/qbl-core/src/channel/blob.rs`: `BlobProgress { hash, downloaded, total, bytes_per_sec, source: BlobSource }`, `enum BlobSource { Local, Mirror(EndpointId), Peer(EndpointId), Url(String) }`; `cancel_blob(hash)` через `CancellationToken` (→ `Cancelled`, временных файлов нет); одновременные `fetch_blob` одного хеша объединяются (второй ждёт результат первого)
- [X] T024 [US2] `crates/qbl-core/tests/channel_blobs.rs`: тестовый провайдер — второй узел, раздающий файл через внутренний `provide_blob(File)` + `Announce { mirror }`; локальный HTTP-сервер на `tokio::net::TcpListener` (отдаёт заданные байты, умеет «слишком длинный ответ»); сценарии: (а) зеркало и пир онлайн → `source = Mirror`, HTTP не запрошен; (б) только пир → `Peer`; (в) никого → `Url`; (г) URL отдаёт другие байты → `HashMismatch`, нет ни `dest`, ни `dest.qbl-part`; (д) URL отдаёт больше `size` → обрыв, `HashMismatch`; (е) нет источников и URL → `NoSources`; (ж) зеркало обрывается на середине → докачка у пира без повторной загрузки полученного (по счётчику байт); (з) `cancel_blob` → `Cancelled`, временных файлов нет; (и) `dest` уже совпадает → без сети; (к) пустой файл; (л) посторонний узел без членства в канале запрашивает хеш → `Permission`
- [X] T025 [US2] `crates/qbl-core/examples/channel_client.rs`: подкоманда `fetch --hash H --size S --dest F [--url U]…` — печать прогресса с `source` и итог

**Checkpoint**: US1 + US2 — полный путь «каталог → мод» для потребителя.

---

## Phase 5: User Story 3 — зеркало на ПК (Priority: P2)

**Goal**: `qbl-seed --blobs <dir>` раздаёт все файлы папки как зеркало и подхватывает изменения.

**Independent Test**: quickstart §2 (ПК-З) и §4.

- [X] T026 [US3] `crates/qbl-core/src/channel/blob.rs`: сканер папки — рекурсивный обход без разыменования symlink'ов, потоковый BLAKE3 (без загрузки файла в память), кэш `channel_blobs` по `(path, size, mtime)`; импорт в FsStore `ImportMode::TryReference` (по образцу `share.rs`), `provide_blob(File)`; готовые файлы объявляются по мере хеширования (`announce_now` не чаще раза в 5 с)
- [X] T027 [US3] `crates/qbl-core/src/channel/blob.rs` + `mod.rs`: `pub async fn provide_all(&self, dir) -> ChannelResult<ProvideReport>`, `pub async fn unprovide(&self, dir)`; `ChannelOptions.mirror: bool` (по умолчанию `false` в `new()` и `seed()`) → `local_announce.mirror`; фоновый переобход каждые 60 с: новые/изменённые хешируются, удалённые и изменённые старые хеши снимаются; лог `blobs.scan files=… bytes=… added=… removed=…`
- [X] T028 [US3] `crates/qbl-tools/src/seed.rs`: флаг `--blobs <dir>` (повторяемый) и `blobs = []` в `seed.toml`; при непустом — `mirror = true` и `provide_all` для каждого; несуществующая папка → код 1; `crates/qbl-tools/src/publish.rs`: подкоманда `hash <file>…` печатает `blake3 size path`
- [X] T029 [US3] Тесты в `crates/qbl-core/tests/channel_blobs.rs`: зеркало с 3 файлами (один в подпапке) → клиент качает каждый, `source = Mirror`; файл, которого нет в папке, — не отдаётся; добавление файла → после переобхода (в тесте интервал через `tokio::time::pause`/параметр) доступен; изменение файла → старый хеш больше не отдаётся; перезапуск зеркала не перехеширует неизменные файлы (счётчик хеширований); сид без `--blobs` работает с версиями как 002 (существующие тесты `tests/channel.rs` зелёные)

---

## Phase 6: User Story 4 — клиент раздаёт скачанное (Priority: P3)

**Goal**: внешнее приложение объявляет свои файлы, другие клиенты качают у него.

**Independent Test**: spec US4; тесты ниже.

- [X] T030 [US4] `crates/qbl-core/src/channel/blob.rs`: `pub async fn provide(&self, hashes: &[Hash], dir) -> ChannelResult<ProvideReport>` — сканер T026, раздаются только файлы с хешем из `hashes`, остальные — `skipped`; повторный вызов для того же `dir` заменяет набор
- [X] T031 [US4] Тесты в `crates/qbl-core/tests/channel_blobs.rs`: клиент B `provide` → клиент C качает у B (`Peer`) без URL; B объявил 1000 хешей → в `Announce` Bloom, C находит B; ложное срабатывание (хеш не из набора, но `contains` = true, подобрать перебором) → у B `Permission`/нет данных, C переходит к URL; B закрыл канал → через `PRESENCE_TTL` (в тесте — `pause`) не считается источником
- [X] T032 [US4] Тест совместимости в `crates/qbl-core/tests/channel_blobs.rs`: узел 003 видит в канале участника, шлющего только `Presence` (эмуляция 002: отключённый `send_announce`), как онлайн без файлов; `fetch_blob` его не спрашивает

---

## Phase 7: Polish & Cross-Cutting

- [X] T033 [P] `docs/seed-windows.md` и `docs/seed-termux.md`: раздел «Зеркало файлов» (`--blobs`, `seed.toml blobs`, переобход 60 с), и что сиды 002 нужно обновить до 003 ради документов
- [X] T034 [P] `README.md`: в разделе «Канал обновлений» — документы и файлы по хешу, ссылка на `specs/003-channel-docs-blobs/contracts/embed-api.md` (без названий внешних приложений)
- [X] T035 Ручной прогон `specs/003-channel-docs-blobs/quickstart.md` §1–§4 на ПК (+ телефон по возможности), включая §3 с бинарями из `git worktree` на `38fda90` (SC-005); результаты в раздел «Прогоны» `quickstart.md`
- [X] T036 `cargo clippy --workspace --all-targets` и `cargo test --workspace` зелёные; `grep -rniE` по репозиторию на название внешнего приложения — пусто

---

## Dependencies & Execution Order

- **Setup (T001–T002)** → T002 обязательно **до** T005/T008 (фикстуры с кода 002).
- **Foundational (T003–T012)**: T003 ∥ T006 ∥ T010; T004 после T003; T005 после T003; T007 после T006; T008 после T005, T006; T009 после T008; T011 после T008 (нужен `online`); T012 после T011.
- **US1 (T013–T020)** → после Foundational. T013 → T014 → T015 → T016 → T017; T018, T020 после T015; T019 по ходу, зелёный в конце.
- **US2 (T021–T025)** → после Foundational; от US1 не зависит (T021 можно начать сразу после Setup). T022 после T021, T012; T023 вместе с T022; T024 после T023; T025 после T022.
- **US3 (T026–T029)** → после US2 (использует `fetch_blob` в тестах и сканер). T028 после T027.
- **US4 (T030–T032)** → после US3 (сканер T026).
- **Polish (T033–T036)** → после всех историй; T035 — после T036 зелёного.

## Parallel Opportunities

- Foundational: T003 (`channel/doc.rs`) ∥ T006 (`channel/announce.rs`) ∥ T010 (`store.rs`).
- US2 `http.rs` (T021) ∥ вся US1 — разные файлы, общий только `channel/mod.rs` (экспорт модуля — одной строкой в конце).
- Polish: T033 ∥ T034.

```text
# Пример параллели Foundational:
T003 crates/qbl-core/src/channel/doc.rs
T006 crates/qbl-core/src/channel/announce.rs
T010 crates/qbl-core/src/store.rs
```

## Implementation Strategy

- **MVP** = Setup + Foundational + US1: подписанный каталог доходит до клиента, подделки/откат/tie-break отвергаются, узлы 002 работают.
- Затем US2 (раздача модов по хешу — вторая половина ценности для потребителя), US3 (зеркало), US4, Polish.
- Задачи выполняются inline, без субагентов на каждую задачу; ревью — один раз в конце (`/code-review`) после `/speckit-converge`.
