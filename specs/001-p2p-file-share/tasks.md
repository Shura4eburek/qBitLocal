---
description: "Task list for qBitLocal — P2P-обмен файлами и постоянные комнаты"
---

# Tasks: qBitLocal — P2P-обмен файлами и постоянные комнаты

**Input**: `/specs/001-p2p-file-share/` — plan.md, spec.md, research.md, data-model.md, contracts/, quickstart.md

**Tests**: включены — plan.md/quickstart.md требуют integration-тестов ядра на localhost (`crates/qbl-core/tests/`) и unit-тестов форматов/крипто.

**Пути**: ядро `crates/qbl-core/src/`, оболочка `src-tauri/src/`, UI `ui/src/`.

## Format: `[ID] [P?] [Story] Description`

---

## Phase 1: Setup

- [x] T001 Создать Cargo workspace `Cargo.toml` (members `crates/qbl-core`, `src-tauri`; edition 2024; `[profile.release]` lto="thin", codegen-units=1, strip=true) и `.gitignore` (target, node_modules, ui/dist)
- [x] T002 Создать `crates/qbl-core/Cargo.toml` с зависимостями: iroh = "=1.7.0", iroh-blobs = "=0.105.0", iroh-gossip = "=0.103.0", pkarr, tokio (full), redb, governor, postcard, serde, chacha20poly1305, blake3, ed25519-dalek, data-encoding, rand, thiserror, anyhow, tracing, n0-future/futures; dev: tempfile, tokio test-util; проверить `cargo tree -i iroh` → одна версия
- [x] T003 Создать `ui/` (Vite + Svelte 5 + TypeScript): `ui/package.json`, `ui/vite.config.ts`, `ui/tsconfig.json`, `ui/index.html`, `ui/src/main.ts`, `ui/src/App.svelte`; зависимости `@tauri-apps/api`, плагины-клиенты (`@tauri-apps/plugin-dialog`, `-notification`, `-autostart`, `-opener`), `lucide-svelte`, dev: `svelte-check`, `vitest`
- [x] T004 Создать `src-tauri/` (Tauri 2.x): `src-tauri/Cargo.toml` (tauri 2, tauri-plugin-autostart, -single-instance (feature deep-link), -deep-link, -notification, -dialog, -opener, qbl-core path-dep), `src-tauri/build.rs`, `src-tauri/src/main.rs` (минимальное окно), `src-tauri/tauri.conf.json` (frontendDist ../ui/dist, devUrl, identifier `com.qbitlocal.app`, окно 1100×720 min 860×560, стандартные декорации ОС), `src-tauri/capabilities/default.json`; корневой `package.json` со скриптами `tauri`, `dev`, `build`
- [x] T005 [P] Дизайн-токены `ui/src/styles/tokens.css` (цвета surface/elevated/border/text/muted/accent/success/warning/danger для light и dark через `[data-theme]`, spacing 4-pt шкала, radius sm/md/lg, font Inter + mono, размеры шрифта, тени, motion durations/easing) и `ui/src/styles/base.css` (reset, scrollbar, focus-ring); вшить Inter в `ui/src/assets/fonts/`
- [x] T006 [P] UI-примитивы только на токенах: `ui/src/lib/ui/Button.svelte` (primary/secondary/ghost/danger, sm/md), `Card.svelte`, `Progress.svelte` (determinate/indeterminate), `Input.svelte`, `Toggle.svelte`, `Badge.svelte` (neutral/success/warning/accent), `Dialog.svelte`, `Toast.svelte` + `ui/src/lib/ui/toast.ts`, `EmptyState.svelte`, `index.ts`
- [x] T007 [P] Форматтеры `ui/src/lib/format.ts` (байты, скорость, ETA, относительное время) + `ui/src/lib/format.test.ts` (vitest)
- [x] T008 [P] i18n `ui/src/lib/i18n.ts` (словари `ui/src/locales/ru.json`, `en.json`, функция `t()`, стор языка)

---

## Phase 2: Foundational

**⚠️ Блокирует все user stories**

- [x] T009 Spike-тест `crates/qbl-core/tests/spike_blobs.rs`: FsStore import `ImportMode::TryReference` файла 1 ГБ (без копии — размер store-dir ≪ файла), download между двумя endpoint'ами на localhost (`RelayMode::Disabled`), export `ExportMode::TryReference`; выяснить API throttling/connection-events провайдера iroh-blobs 0.105 и записать вывод в `specs/001-p2p-file-share/research.md` (R2, R6)
- [x] T010 [P] Ошибки `crates/qbl-core/src/error.rs`: `CoreError` с кодами `InvalidInvite, NotFound, DiskFull, RoomFull, RoomNotFound, Io, Network, Internal` (thiserror) и `code()`
- [x] T011 [P] Identity `crates/qbl-core/src/identity.rs`: загрузка/генерация `identity.key` (ed25519, 32 B) в data-dir, ник «string 1–32», по умолчанию имя пользователя ОС
- [x] T012 [P] Settings `crates/qbl-core/src/settings.rs`: структура по data-model.md со всеми дефолтами (autostart=false, start_minimized=true, close_to_tray=true, download_dir=`~/Downloads/qBitLocal`, лимиты 0, max_connections_total=100, max_peers_per_share=8, idle_disconnect_min=5, relay_url=null, use_dht=false, theme=system, language=ru, notifications=true, keep_seeding_after_complete=true), load/save `settings.json` атомарно, валидация
- [x] T013 [P] Store `crates/qbl-core/src/store.rs`: redb `state.redb`, таблицы shares, downloads, rooms, room_events (ключ (room, lamport, id)), room_peers; postcard-сериализация; методы CRUD
- [x] T014 [P] Events `crates/qbl-core/src/events.rs`: `CoreEvent` (TransferProgress батч, TransferState, PeersUpdate, RoomEvent, RoomPresence, NetStatus) + broadcast-канал; батчер прогресса раз в 500 мс
- [x] T015 Net `crates/qbl-core/src/net.rs`: `Endpoint` с secret key из identity, relay mode (default n0 / custom `relay_url` / disabled для тестов), discovery n0 + mDNS, `Router` с регистрацией ALPN; watcher типа пути (Direct/Relay/Mixed/None) по EndpointId; `net_status()`
- [x] T016 Фасад `crates/qbl-core/src/lib.rs`: `Node::start(NodeConfig{data_dir, ...})` поднимает identity, settings, store, net, blobs FsStore (`<data>/blobs`), gossip; `shutdown()`; `subscribe()` → CoreEvent; профиль через env `QBL_PROFILE` (отдельный data-dir)
- [x] T017 Tauri-каркас `src-tauri/src/main.rs`: запуск `Node` в tokio, `State<AppState>`, форвард CoreEvent → Tauri events по contracts/ipc.md (`transfer://progress`, `transfer://state`, `peers://update`, `room://event`, `room://presence`, `net://status`); плагины single-instance, dialog, opener, notification
- [x] T018 [P] DTO `src-tauri/src/dto.rs` (ShareDto, DownloadDto, InvitePreviewDto, PeerDto, RoomDto, RoomEventDto, AppError{code,message}) и `src-tauri/src/commands.rs` с `identity_get`, `identity_set_nickname`, `settings_get`, `settings_set`, `net_status`
- [x] T019 [P] Типизированный API `ui/src/lib/api.ts` (invoke/listen-обёртки по contracts/ipc.md, типы DTO) и сторы `ui/src/lib/stores/{net.ts,settings.ts}`
- [x] T020 Shell UI `ui/src/App.svelte` + `ui/src/lib/Sidebar.svelte`: боковая навигация (Передачи, Комнаты, Настройки), статус сети внизу (online, relay), роутинг по стору; тема из настроек → `data-theme`

**Checkpoint**: приложение запускается, показывает пустые экраны и статус сети.

---

## Phase 3: User Story 1 — Одноразовая передача (P1) 🎯 MVP

**Goal**: отправитель создаёт раздачу и приглашение; получатель качает с докачкой и проверкой.

**Independent Test**: два профиля/машины, файл ≥ 10 ГБ, хэш совпадает; обрыв и перезапуск → докачка.

### Tests

- [x] T021 [P] [US1] Unit `crates/qbl-core/src/invite.rs` (#[cfg(test)]): roundtrip `qbl1`+base32(postcard(InviteV1)), `providers ≤ 4`, мусор/чужой префикс/неизвестная версия → `InvalidInvite`
- [x] T022 [P] [US1] Integration `crates/qbl-core/tests/transfer.rs`: файл и папка (вложенные, Unicode-имена) A→B на localhost, побайтное совпадение; выбор подмножества файлов (FR-011)
- [x] T023 [P] [US1] Integration `crates/qbl-core/tests/resume.rs`: прервать загрузку на ~50% (shutdown B), перезапустить B на том же data-dir → докачка без повторной загрузки полученного; отправитель офлайн → `WaitingForPeers`, вернулся → продолжение

### Implementation

- [x] T024 [US1] `crates/qbl-core/src/invite.rs`: `InviteV1 { root_hash, name, total_size, file_count, providers (≤ 4), created_at }`, encode/decode, `.qbl`-файл (одна строка UTF-8), парсинг `qbl://invite/<text>`
- [x] T025 [US1] `crates/qbl-core/src/share.rs`: создание раздачи из файла/папки (обход, `ImportMode::TryReference`, `Collection`, прогресс `Preparing{progress}`), состояния `Preparing → Active ⇄ Paused → Stopped`, `Error{reason}` при изменении/удалении исходника; Stopped — удалить тег блоба; восстановление активных раздач при старте; `invite()`
- [x] T026 [US1] `crates/qbl-core/src/download.rs`: старт по приглашению (повторное открытие → существующая загрузка), проверка свободного места ≥ остаток (`DiskFull`), store в `<target>/.qbl-store`, состояния `Queued → Connecting → Downloading ⇄ Paused / WaitingForPeers → Verifying → Exporting → Completed`, `Error{reason}`; ретраи с backoff; выбор файлов; export TryReference с санитизацией имён под ОС; восстановление при старте; прогресс/скорость/ETA в CoreEvent
- [x] T027 [US1] Команды `src-tauri/src/commands.rs`: `share_create, share_list, share_pause, share_resume, share_stop, share_invite, share_save_invite, invite_inspect, download_start, download_list, download_pause, download_resume, download_remove, download_open_folder`
- [x] T028 [US1] Открытие приглашений ОС: `src-tauri/tauri.conf.json` — fileAssociations `.qbl`, deep-link схема `qbl`; `src-tauri/src/main.rs` — argv первого запуска и single-instance callback → событие `app://open-invite`
- [x] T029 [P] [US1] Стор `ui/src/lib/stores/transfers.ts` (подписка на progress/state, мердж с list)
- [x] T030 [US1] Экран `ui/src/routes/Transfers.svelte`: список раздач и загрузок (имя, размер, прогресс, скорость ↓/↑, ETA, бейдж «Напрямую»/«Relay», статус), действия пауза/продолжить/удалить/открыть папку; кнопки «Поделиться» и «Открыть приглашение»; drag-and-drop файла/.qbl в окно; EmptyState
- [x] T031 [US1] Диалог `ui/src/routes/ShareDialog.svelte`: выбор файла/папки, прогресс подготовки, затем «Сохранить приглашение» (.qbl) и «Скопировать ссылку»
- [x] T032 [US1] Диалог `ui/src/routes/OpenInviteDialog.svelte`: вставка текста/файла, превью (имя, размер, дерево файлов с чекбоксами), папка назначения, предупреждение о нехватке места, «Скачать»; открывается по `app://open-invite`
- [x] T033 [US1] Ошибки и уведомления: маппинг `AppError.code` → локализованные тосты в `ui/src/lib/errors.ts`; системное уведомление о завершении загрузки в `src-tauri/src/main.rs`

**Checkpoint**: MVP — передача работает end-to-end.

---

## Phase 4: User Story 2 — Несколько получателей (P2)

**Goal**: рой получателей, лимит соединений, очередь, idle, список участников.

**Independent Test**: A + B + C; C получает часть данных от B; при `max_peers_per_share=1` второй — «В очереди».

### Tests

- [x] T034 [P] [US2] Integration `crates/qbl-core/tests/swarm.rs`: B скачал, A приостановил отдачу → C докачивает у B; `Stopped` от A → B перестаёт отдавать; поддельный `Stopped` (чужая подпись) игнорируется
- [x] T035 [P] [US2] Integration `crates/qbl-core/tests/limits.rs`: `max_peers_per_share=1` → второй клиент получает busy и встаёт в `Queued`, затем подключается после освобождения; idle-отключение по тайм-ауту (тестовый тайм-аут 1 с)

### Implementation

- [x] T036 [US2] `crates/qbl-core/src/swarm.rs`: gossip-топик `blake3("qbl/share" || root_hash)`, шифрование ключом из root_hash, сообщения `Have{endpoint_id, have_bytes}`, `Gone{endpoint_id}`, `Stopped{root_hash, signature}` (проверка подписи исходного отправителя из приглашения); динамический список провайдеров для Downloader; раздача рою после завершения (`keep_seeding_after_complete`)
- [x] T037 [US2] `crates/qbl-core/src/hello.rs`: ALPN `qbl/hello/1` — обмен ником/версией, ответ `Busy{queue_pos}`
- [x] T038 [US2] `crates/qbl-core/src/limits.rs` (часть соединений): счётчики `max_connections_total`/`max_peers_per_share`, отказ сверх лимита через provider-хук (по выводу T009), FIFO-очередь ожидающих, idle-отключение > `idle_disconnect_min`, QUIC max_idle_timeout 60 с
- [x] T039 [US2] Пиры раздачи: `crates/qbl-core/src/share.rs` + `download.rs` — `peers_of(id)` → PeerDto (ник, conn_type, rtt, скорости, прогресс, Active/Queued/Idle), события `PeersUpdate` раз в 1 с для открытой раздачи; команда `peers_of` в `src-tauri/src/commands.rs`
- [x] T040 [US2] Экран `ui/src/routes/ShareDetail.svelte`: детали раздачи/загрузки, вкладка «Участники» (таблица пиров, бейджи типа соединения, статус «В очереди»), кнопка «Остановить раздачу» с подтверждением

**Checkpoint**: US1 + US2 работают.

---

## Phase 5: User Story 3 — Постоянные комнаты (P3)

**Goal**: создание/вход по ID, чат, общие файлы, история, работа без создателя.

**Independent Test**: A создаёт, B и C входят по ID, чат и файл; A офлайн — B и C работают, D входит без A; перезапуск — история на месте.

### Tests

- [x] T041 [P] [US3] Unit `crates/qbl-core/src/room/id.rs` и `crypto.rs` (#[cfg(test)]): формат `qbl-` + base32 с дефисами каждые 6 символов, ввод игнорирует дефисы/пробелы/регистр; HKDF-производные детерминированы; seal/open; неверная подпись/ключ → отброс
- [x] T042 [P] [US3] Integration `crates/qbl-core/tests/room.rs`: A,B,C в комнате (bootstrap через кэш/прямой адрес, без pkarr), чат ≤ 2 с, C офлайн → догон через room-sync; A офлайн → B↔C работают; `member_limit=2` → третий получает `RoomFull`; room-sync без верного challenge-ответа отклоняется

### Implementation

- [x] T043 [P] [US3] `crates/qbl-core/src/room/id.rs`: `RoomSecret` 16 B, отображение/парсинг, HKDF-BLAKE3 с контекстами `"qbl room key v1"`, `"qbl room topic v1"`, `"qbl room rendezvous v1"`
- [x] T044 [P] [US3] `crates/qbl-core/src/room/crypto.rs`: XChaCha20-Poly1305 seal/open с `room_key`; подпись/проверка событий endpoint-ключом
- [x] T045 [US3] `crates/qbl-core/src/room/event.rs`: `RoomEvent { id = blake3(signed bytes), author, lamport (max(seen)+1), wall_time, body }`, body: `Chat{text ≤ 4000}`, `FileShared{root_hash, name, size, file_count}`, `FileRemoved{root_hash}` (только автор FileShared), `Meta{name, member_limit}` (только создатель; name «string 1–64», member_limit по умолчанию 20, «2–50»), `Join{nickname}`, `Leave`; валидация, дедуп, порядок (lamport, wall_time, id)
- [x] T046 [US3] `crates/qbl-core/src/room/sync.rs`: ALPN `qbl/room-sync/1` — challenge-response `blake3_keyed(room_key, nonce || client_endpoint_id)`, `SyncRequest{topic_id, after, limit ≤ 1000}` → поток событий + `End{more}`; `RoomFull` при presence ≥ member_limit для неизвестного клиента
- [x] T047 [US3] `crates/qbl-core/src/room/rendezvous.rs`: pkarr-запись TXT `_qbl` (зашифрованный список ≤ 20 EndpointId, TTL 30 мин), publish каждые 30 мин и при входе/выходе через n0 pkarr relay, Mainline DHT если `use_dht`; resolve при входе по ID; объединение с кэшем `known_peers` (≤ 64, LRU)
- [x] T048 [US3] `crates/qbl-core/src/room/mod.rs`: create/join/leave/list, gossip-подписка на topic_id, `Presence` каждые 60 с, применение лимита участников (отказ в hello/sync, не добавлять в gossip-вид), сохранение событий в store, `last_read`/непрочитанные, `FileShared` → раздача через share.rs, скачивание файла комнаты от любого участника с ним
- [x] T049 [US3] Команды `src-tauri/src/commands.rs`: `room_create, room_join, room_list, room_leave, room_messages, room_send, room_share_file, room_download_file`; уведомление о новом сообщении, если окно не в фокусе
- [x] T050 [P] [US3] Стор `ui/src/lib/stores/rooms.ts` (список, непрочитанные, presence, пагинация сообщений)
- [x] T051 [US3] Экран `ui/src/routes/Rooms.svelte`: список комнат (имя, онлайн, непрочитанные), кнопки «Создать комнату» (диалог: имя, лимит) и «Присоединиться к постоянной комнате» (ввод ID); ошибки «Комната не найдена или никого нет онлайн», «Комната заполнена»
- [x] T052 [US3] Экран `ui/src/routes/RoomView.svelte`: чат (лента, автоскролл, подгрузка вверх, поле ввода Enter/Shift+Enter), панель участников онлайн, вкладка «Файлы» (выложить файл, скачать, удалить своё), копирование ID комнаты, «Покинуть комнату»

**Checkpoint**: все три истории работают.

---

## Phase 6: User Story 4 — Настройки и ограничения (P4)

**Goal**: лимиты скорости, автозапуск, трей, relay, тема, язык, уведомления.

**Independent Test**: лимит отдачи 1024 КБ/с → ≈ 1 МБ/с ±10%; автозапуск → после входа в систему в трее.

- [x] T053 [P] [US4] Integration `crates/qbl-core/tests/rate_limit.rs`: upload-лимит 1 МБ/с на 20 МБ → длительность 20 с ±10%; download-лимит аналогично; смена лимита на лету
- [x] T054 [US4] `crates/qbl-core/src/limits.rs` (скорость): глобальные token-bucket (governor) на download/upload, применение в provider/download-путях (по выводу T009), горячее обновление из settings
- [x] T055 [US4] Применение настроек в `crates/qbl-core/src/lib.rs`: смена `relay_url` пересоздаёт endpoint-конфиг relay, `use_dht`, `max_*`, `idle_disconnect_min` без перезапуска где возможно; иначе флаг «нужен перезапуск»
- [x] T056 [US4] Трей и окно `src-tauri/src/tray.rs`: иконка, меню (Открыть, Пауза всего, Выход), close_to_tray, start_minimized; автозапуск через tauri-plugin-autostart с аргументом `--minimized`
- [x] T057 [US4] Экран `ui/src/routes/Settings.svelte`: секции Общие (ник, язык, тема, автозапуск, трей, уведомления), Загрузки (папка, продолжать раздачу после завершения), Сеть (лимиты ↓/↑ КБ/с с «без лимита», макс. соединений, пиров на раздачу, idle-отключение, свой relay URL с валидацией, Mainline DHT с пояснением), О программе (версия, EndpointId)
- [x] T058 [US4] Онбординг `ui/src/routes/Onboarding.svelte`: первый запуск — ник и папка загрузок

---

## Phase 7: Polish

- [x] T059 [P] Иконки приложения `src-tauri/icons/` (`npx tauri icon` из исходного SVG `src-tauri/icons/source.svg`) и иконка файла .qbl
- [x] T060 Бандл `src-tauri/tauri.conf.json`: NSIS `installMode: currentUser`, `webviewInstallMode: embedBootstrapper`, языки установщика ru/en, productName qBitLocal, версия 0.1.0
- [x] T061 [P] Edge cases: сон/пробуждение (переподключение по `net://status`), имена с недопустимыми для Windows символами, папки с тысячами файлов (виртуализация списка в `ui/src/routes/OpenInviteDialog.svelte`), файлы > 4 ГБ
- [x] T062 [P] Логи: `tracing` в файл `<data>/logs/` с ротацией (`src-tauri/src/main.rs`), без содержимого сообщений и ключей
- [x] T063 [P] `README.md`: что это, установка, как передать файл, комнаты, свой relay, про Mainline DHT и правовую оговорку
- [x] T064 Проверки: `cargo clippy --workspace -- -D warnings`, `cargo test --workspace`, `npm --prefix ui run check`, `npm --prefix ui run test`
- [x] T065 Локальная сборка `npm run tauri build` → установщик NSIS; прогон сценариев `specs/001-p2p-file-share/quickstart.md` с двумя профилями

---

## Dependencies & Execution Order

- Setup (T001–T008) → Foundational (T009–T020) → US1 → US2 → US3 → US4 → Polish.
- **US1** зависит только от Foundational. **US2** использует share/download из US1. **US3** использует share/download (файлы комнаты) из US1, независим от US2. **US4** — limits.rs дополняет файл из US2 (T038 → T054).
- T009 (spike) блокирует T025, T026, T038, T054.
- Внутри историй: тесты → модели/форматы → сервисы → команды → UI.

## Parallel Opportunities

- Setup: T005, T006, T007, T008 параллельно после T003.
- Foundational: T010–T014 параллельно; T018, T019 параллельно после T016/T017.
- US1: T021–T023 параллельно; T029 параллельно с T027.
- US3: T041, T042, T043, T044, T050 параллельно.

## Implementation Strategy

1. Setup + Foundational → каркас запускается.
2. **MVP = US1** → стоп, проверка quickstart сценариев 1–2 на двух профилях.
3. US2 → US3 → US4 → Polish, после каждой — `cargo test` и ручная проверка истории.

## Phase 8: Convergence

- [x] T066 Обмен частями между получателями во время загрузки (получатель с неполной копией отдаёт уже проверенные части; загрузка берёт диапазоны у нескольких источников) per FR-008, SC-005 (partial) — частично: получатель отдаёт уже проверенный префикс; iroh-blobs 0.105 не умеет запрашивать у провайдера только его диапазоны, поэтому запрос, которому нужен хвост (проверка размера), уходит к полному источнику; партнёр, не давший данных, пропускается 60 с, место в очереди сохраняется
- [x] T067 Поиск сидеров роя без отправителя: получатель приглашения находит других получателей, когда отправитель офлайн (например, rendezvous-запись раздачи по ключу из root hash, как у комнат) per FR-008, US1/AC5 (partial)
- [x] T068 Прогресс каждого получателя в списке участников раздачи (`PeerDto.progress` для раздачи сейчас всегда `null`) в `crates/qbl-core/src/share.rs` per FR-014 (partial)
- [x] T069 Сидер, который был офлайн во время `Stopped`, перестаёт раздавать после возвращения (проверка статуса раздачи у отправителя или повтор подписанного `Stopped`) per FR-010 (partial)
- [x] T070 Пауза загрузки при нехватке места во время передачи, а не только между попытками, в `crates/qbl-core/src/download.rs` per Edge Cases: недостаточно места (partial)
- [x] T071 Замер простоя релизной сборки (ОЗУ всех процессов приложения ≤ 150 МБ, CPU < 1%) и правки при превышении per SC-006 (partial) — релиз, простой: в трее 1 процесс, 16 МБ private / 50 МБ WS, CPU 0,16% ядра (окно при закрытии в трей уничтожается вместе с WebView2); с открытым окном 227 МБ private, из них ~210 МБ — WebView2
- [x] T072 Проверка установщика: установка без прав администратора, ассоциация `.qbl` и ссылки `qbl://`, удаление per FR-024 (partial)

## Phase 9: Convergence

- [x] T073 Запрашивать у получателя с неполной копией только те диапазоны, что у него есть (свой план запросов поверх iroh-blobs: префикс до его `have` — у него, остальное и проверка размера — у полного источника), чтобы второй получатель брал ≥30% у первого во время одновременной загрузки, в `crates/qbl-core/src/download.rs` per SC-005, FR-008 (partial) — второй получатель взял 57% (14 из 24 МиБ) у первого в тесте `second_receiver_takes_from_first_while_both_download`
- [x] T074 Снизить память WebView2 при открытом, но неактивном окне (например `MemoryUsageTargetLevel = Low` при свёрнутом/нефокусном окне) и повторить замер простоя, в `src-tauri/src/main.rs` per SC-006 (partial) — без фокуса WS 103 МБ (с фокусом 390), private commit WebView2 ~230 МБ не снижается; в трее 16 МБ
- [x] T075 Заполнять `PeerDto.rtt_ms` из данных соединения iroh для раздач и загрузок в `crates/qbl-core/src/share.rs`, `crates/qbl-core/src/download.rs` per FR-005, contracts/ipc.md (partial)
- [x] T076 Нагрузочная проверка целостности: большой файл (≥20 ГБ локально) с 3+ обрывами связи и перезапусками, сверка хеша per SC-004 (missing) — `tests/big_transfer.rs` (ignored): 20 ГБ, 3 перезапуска получателя и пауза отправителя, побайтное совпадение (46 мин, упор в один HDD)
