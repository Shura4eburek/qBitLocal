---
description: "Task list for 004-friends-direct-messages"
---

# Tasks: Друзья и личные сообщения (личка)

**Input**: Design documents from `specs/004-friends-direct-messages/`

**Prerequisites**: plan.md, spec.md, research.md (R1–R10), data-model.md, contracts/ (formats.md, ipc.md), quickstart.md

**Tests**: включены. Plan и quickstart требуют unit- и in-process тестов: вывод секрета, рукопожатие, третий с кодом, доставка, удаление, совместимость баз и сообщений.

**Organization**: по user stories из spec.md: US1 добавить друга и переписываться (P1), US2 онлайн и непрочитанные (P2), US3 файлы (P2), US4 удаление (P3).

## Format: `[ID] [P?] [Story] Description`

- **[P]**: можно параллельно (разные файлы, нет зависимости от незавершённых задач)
- **[Story]**: US1–US4
- Пути указаны от корня репозитория.
- Неизменяемые ограничения:
  - форматы 001–003 (`RoomMsg::{Event, Presence, Announce}`, `Body`, `InviteV1`, `qbl/room-sync/1`, `qbl/hello/2`) — байт-в-байт;
  - `RoomRecord` и таблица `rooms` не меняются;
  - предел gossip 4096 не поднимать;
  - новые варианты enum'ов — только в конец;
  - секрет лички не уходит в UI, логи и по сети.

---

## Phase 1: Setup

- [X] T001 Снять фикстуру базы прошлой версии до изменений store. Временный тест в `crates/qbl-core/src/store.rs` создаёт `state.redb` с одной комнатой (`RoomRecord` с детерминированным секретом `[3;16]`), двумя событиями `Chat` и `room_peers` и копирует файл в `crates/qbl-core/tests/fixtures/v003/state.redb`. Затем тест заменяется постоянным `fixture_v003_db_opens`: `Store::open` на копии фикстуры, `list_rooms()` = 1, события читаются (quickstart №13).
- [X] T002 [P] Снять фикстуру декодера 003. В `crates/qbl-core/src/room/mod.rs` (тест-модуль, рядом с `v002_messages`) завести локальную копию enum'а `RoomMsg` 003 (`Event`, `Presence`, `Announce`) для проверки «декодер 003 пропускает новый вариант». Тест пишется в T008.

---

## Phase 2: Foundational (блокирует все истории)

**Purpose**: вывод секрета пары, формат кода, хранилище, `RoomMsg::Dm`, режим лички в `Live`.

- [X] T003 [P] `crates/qbl-core/src/friend/pair.rs`: `pub(crate) fn dm_secret(me: &SecretKey, friend: &EndpointId) -> Result<RoomSecret>`.
  - Шаги: `ed25519_dalek::SigningKey::from_bytes(&me.to_bytes()).to_scalar_bytes()`, `friend.as_verifying_key().to_montgomery().mul_clamped(scalar)`.
  - Если `dh == [0;32]`, вернуть `CoreError::FriendInvalid`.
  - `secret = blake3::derive_key("qbl dm v1 secret", dh ‖ min(me_pub, friend) ‖ max(me_pub, friend))[..16]`.
  - Модуль `friend` объявить в `crates/qbl-core/src/lib.rs`.
- [X] T004 [P] Unit-тесты в `crates/qbl-core/src/friend/pair.rs`:
  - `dm_secret(a, B) == dm_secret(b, A)`;
  - разные пары дают разные секреты;
  - секрет ≠ `RoomSecret` комнат с теми же байтами;
  - топик лички ≠ топику канала `channel_room()`;
  - нулевая точка (малый порядок, например все нули как pubkey, если `from_bytes` её примет) → ошибка.
- [X] T005 [P] `crates/qbl-core/src/friend/code.rs`:
  - `FriendCodeV1 { version: u8 = 1, creator: iroh::EndpointAddr, token: [u8;16], expires_at: u64 }`, `creator` с прямыми адресами «≤ 4»;
  - `encode()` = `qblf1` + base32-lowercase-nopad(postcard);
  - `decode(text)` без учёта пробелов и регистра, ошибка `CoreError::FriendCodeInvalid`;
  - `enum Kind { Friend, Room, Invite, Unknown }` и `classify(text)` по contracts/formats.md: `qblf1` → Friend; `qbl1`/`qbl://` → Invite; `RoomSecret::parse` ок → Room.
- [X] T006 [P] Unit-тесты в `crates/qbl-core/src/friend/code.rs`:
  - roundtrip с пробелами и верхним регистром;
  - мусор и обрезанный код → `FriendCodeInvalid`;
  - `classify` на коде друга, `RoomSecret::random().display()`, `InviteV1::encode()`, `qbl://invite/…` и «hello».
- [X] T007 `crates/qbl-core/src/store.rs`: новые таблицы и записи (postcard) дословно по data-model.md:
  - `friends: Table<32>` → `FriendRecord { endpoint_id: [u8;32], nickname: String /* ≤ 64 */, alias: Option<String> /* ≤ 64 */, added_at: u64, removed_by_peer: bool }`;
  - `dm_rooms: Table<16>` → `DmRecord { friend: [u8;32], joined_at: u64, synced: Option<EventKey>, unread: u32 }`;
  - `dm_pending: Table<56>` (секрет 16 + `EventKey` 40, значение пустое);
  - `friend_codes: Table<16>` → `FriendCodeRecord { token: [u8;16], created_at: u64, expires_at: u64, state: CodeState }`, `enum CodeState { Active, Redeemed { by: [u8;32], at: u64 }, Revoked }`;
  - `friend_redeems: Table<32>` → `FriendRedeem { code: String, added_at: u64, last_error: Option<String> }`;
  - методы `put/get/list/delete` для каждой таблицы;
  - `redeem_code(token, by, now) -> RedeemOutcome { Accepted, Used, Expired, Revoked, Unknown }` атомарно, в одной транзакции записи, с идемпотентностью для того же `by`;
  - `delete_dm(secret)` удаляет `dm_rooms`, `dm_pending` с префиксом и `room_events` с префиксом;
  - `pending_keys(secret)`, `remove_pending(secret, ids, through)`.

  Существующие таблицы и записи не трогать.
- [X] T008 `crates/qbl-core/src/room/mod.rs`: новый вариант `RoomMsg::Dm(DmMsg)` строго **последним** (индекс 3).
  - `#[derive(Serialize, Deserialize)] enum DmMsg { Nudge, Ack { ids: Vec<[u8;32]>, through: Option<EventKey> } }`, `ids` «≤ 64» (при приёме лишние отбросить).
  - В `receive` сообщение `Dm` в не-личке игнорируется.
  - Тесты:
    - `v003_decoder_skips_dm` (копия enum'а из T002 не декодирует `Dm`, а `Presence`/`Event` 003 декодирует);
    - `fixtures_v002_roundtrip` остаётся зелёным.
- [X] T009 `crates/qbl-core/src/room/mod.rs`: `Live.dm: Option<DmLive>`, `struct DmLive { friend: EndpointId, synced: Option<EventKey>, acked_live: bool /* catch-up этой сессии завершён */ }`.
  - `Live::admits` для лички:
    - `author ∈ {me, friend}`, иначе `false`;
    - `Chat`, `Join`, `FileShared` — да;
    - `FileRemoved` — только автор файла;
    - `Meta`, `Leave`, `Release`, `Document` — `false`.

    Для этого в `Live` нужен `me` или передача `me` параметром.
  - `Shared::admit`: личка → `client == friend`.
  - `on_presence`: личка → принимать только `id == friend`.
  - `catch_up_after`: личка → `synced`.
  - `Shared::room_by_topic` находит личку как обычную комнату.
- [X] T010 Unit-тесты в `crates/qbl-core/src/room/mod.rs` (рядом с `room_rules`):
  - в личке событие автора C отклонено;
  - `Meta` и `Leave` отклонены;
  - `FileRemoved` чужого файла отклонён;
  - `admit(C) == false`, `admit(friend) == true`;
  - `catch_up_after` лички = `synced`, даже при `lamport > 200`.
- [X] T011 `crates/qbl-core/src/error.rs`: варианты `FriendCodeInvalid`, `FriendCodeOwn`, `FriendCodeUsed`, `FriendCodeExpired`, `FriendCodeRevoked`, `FriendCodeInRoomField`, `RoomIdInFriendField`, `InviteInFriendField`, `FriendRemoved`, `FriendInvalid` с кодами, как в contracts/ipc.md. В `src-tauri/src/dto.rs` (или где маппится `AppError.code`) — те же коды.

**Checkpoint**: `cargo test -p qbl-core` зелёный, поведение комнат не изменилось.

---

## Phase 3: User Story 1 — Добавить друга и переписываться (P1) 🎯 MVP

**Goal**: код → дружба у обоих → одна общая личка, сообщения и история после перезапуска; надёжная доставка со статусом.

**Independent Test**: quickstart №1–№9, №13–№16 в `crates/qbl-core/tests/friends.rs`; вручную шаги 1–2 и 4 на двух профилях.

### Tests for User Story 1

- [X] T012 [P] [US1] `crates/qbl-core/tests/friends.rs`: помощник `pair_nodes()` (два `Node` in-process, `RelayChoice::Disabled`, адреса друг друга в `lookup`, как в `tests/room.rs`) и тест-хуки, нужные ниже. Сценарии quickstart:
  - №1: код → дружба, сообщение ≤ 2 с, перезапуск обоих узлов на тех же каталогах → друг и история на месте;
  - №2: встречные коды;
  - №3: свой код, повтор и потерянный ответ (хук `debug_drop_redeem_reply`);
  - №4: третий C с погашенным кодом, pull лички у A → отказ, событие от C отклонено;
  - №5: создатель офлайн → `pending` → завершение ≤ 30 с после старта A.
- [X] T013 [P] [US1] `crates/qbl-core/tests/friends.rs`, доставка:
  - №6: 300 + 5 сообщений офлайн, у обоих 305;
  - №7: 4000 символов «я» и `FileShared` с invite > 4 КБ при обоих онлайн, `delivered = true`;
  - №8: хук `debug_drop_next_ack`, после повтора `delivered = true`;
  - №9: B офлайн → `delivered = false` → B онлайн → `true`.
- [X] T014 [P] [US1] `crates/qbl-core/tests/friends.rs`:
  - №15: `room_join(код друга)` → `FriendCodeInRoomField`; `friend_add(ID комнаты)` → `RoomIdInFriendField`; `friend_add(invite)` → `InviteInFriendField`;
  - №16: `room_list()` без личек, `room_leave("dm-…")` → ошибка.

### Implementation for User Story 1

- [X] T015 [US1] `crates/qbl-core/src/friend/proto.rs`: ALPN `qbl/friend/1`, кадр = `u32 LE` + postcard, длина «≤ 4096», тайм-аут шага 10 с.
  - Типы: `FriendReq { Redeem { version: u16, token: [u8;16], nickname: String }, Removed }`, `FriendResp { Accepted { nickname }, Used, Expired, Revoked, Unknown, Ok }`.
  - `FriendHandler: ProtocolHandler`: `Redeem` → `store.redeem_code(token, remote_id, now)` с постоянным сравнением токена (поиск по ключу token, без перебора), затем колбэк `on_accepted(remote_id, nickname)`. `Removed` → колбэк `on_removed(remote_id)` → `Ok`.
  - Клиент: `redeem(endpoint, addr, token, nickname) -> Result<FriendResp>`, `notify_removed(endpoint, id)` (тайм-аут 5 с).
  - Регистрация `.accept(friend::proto::ALPN, …)` в `crates/qbl-core/src/lib.rs` через late-bound backend, как `LateBackend` у room-sync.
- [X] T016 [US1] `crates/qbl-core/src/room/mod.rs`: API лички в `Rooms`.
  - `open_dm(secret, friend, rec: &DmRecord)`: `load_live` + `Live.dm` **до** `subscribe`; bootstrap `[friend]` + `room_peers`; rendezvous не публикуется (`publish_rendezvous`/`spawn_publish` пропускают лички); в фоне catch-up у друга, затем `Join` и `send_presence`.
  - `close_dm(secret)`: отписка, abort задачи.
  - `restore()` поднимает и комнаты из `list_rooms()`, и лички из `list_dm_rooms()` (через `open_dm`).
  - `list()` и `info()` обрабатывают только `rooms`, лички туда не попадают.
- [X] T017 [US1] `crates/qbl-core/src/room/mod.rs`: водяной знак и `Ack`/`Nudge` (research R3–R4).
  - `catch_up_from` для лички: после полного pull (не упёрся в `MAX_EVENTS`) `synced = max(synced, max key)` → `DmRecord.synced`; затем `acked_live = true` и отправка `Dm::Ack { through: synced }`.
  - `publish_event` в личке: ключ кладётся в `dm_pending`. Если `seal_msg(...).len() > sender.max_content_size()` или `broadcast` вернул ошибку, сразу шлём `Dm::Nudge`. Ошибку `broadcast` больше не глотать молча: `tracing::debug!`.
  - Приём `Event` от друга по gossip в личке → `Dm::Ack { ids: [id], through: None }`, только если `acked_live`, иначе ждём catch-up.
  - Приём `Nudge` → `catch_up_from(friend)` → `Ack { through: synced }`, даже если pull пуст.
  - Приём `Ack` → `remove_pending(secret, ids, through)` → `CoreEvent::DmDelivered { id: "dm-<friend>", event_ids }`.
  - Тик: каждые 10 с, если друг онлайн и `dm_pending` не пуст → `Nudge`.
  - `event_dto` для лички: `room = "dm-<friend>"`, `dm = friend`, `delivered = mine && !pending`; для комнат `dm: null`, `delivered: null`.
- [X] T018 [US1] `crates/qbl-core/src/friend/mod.rs`: `Friends`, сервис поверх `Rooms`, `Store`, `Endpoint`.
  - `code_create()`: токен `rand`, `expires_at = now + 7·86400`, `FriendCodeV1 { creator: endpoint.addr() с ≤ 4 прямыми адресами }`, запись `Active`.
  - `code_list()`, `code_revoke(token)`.
  - `add(text)`:
    1. `classify` → подсказки T014;
    2. `creator.id == me` → `FriendCodeOwn`;
    3. `expires_at < now` → `FriendCodeExpired`;
    4. `lookup.add_endpoint_info(creator)`, `proto::redeem`;
    5. `Accepted` → `become_friends(creator.id, nickname)` → `FriendAddResult::Added`;
    6. ошибка сети → `friend_redeems` → `Pending`;
    7. `Used`/`Expired`/`Revoked`/`Unknown` → соответствующая ошибка.

    Ввод не завершается локально на «уже друзья» (research R2).
  - `become_friends(id, nick)`, общий для обеих сторон:
    - upsert `FriendRecord` (`removed_by_peer = false`, ник обновить);
    - `DmRecord` (новый, или у существующего `synced = None`);
    - `open_dm`; у уже открытой лички — catch-up, затем `Join`;
    - `CoreEvent::FriendUpdate`.
  - Тик раз в 30 с: повтор для `friend_redeems` до `expires_at`, `CoreEvent::FriendPending`.
  - Чистка `friend_codes` с `now ≥ expires_at`.
- [X] T019 [US1] `crates/qbl-core/src/friend/mod.rs` и `crates/qbl-core/src/room/mod.rs`: публичный API `Node`:
  - `friend_code_create/list/revoke`, `friend_add`, `friend_pending`, `friend_pending_cancel`, `friend_list -> Vec<FriendInfo>`.
  - `FriendInfo { endpoint_id, short_id /* 6 символов */, nickname, alias, online, unread_count, removed_by_peer, added_at, dm_id }`.
  - `Node::joined(id)` принимает `dm-<endpoint_id>` и переводит его через `dm_secret` в секрет, если друг есть; иначе `RoomNotFound`.
  - `room_leave("dm-…")` → ошибка `Internal("use friend_remove")`.
  - `room_join` с кодом друга → `FriendCodeInRoomField` (`classify` до `RoomSecret::parse`).
  - Запуск `Friends` и его тика — в `crates/qbl-core/src/lib.rs` рядом с `rooms.tick`.
- [X] T020 [US1] `crates/qbl-core/src/events.rs`: `CoreEvent::FriendUpdate(serde_json::Value)`, `FriendRemoved { endpoint_id }`, `FriendPending(Value)`, `DmDelivered { id, event_ids }`, `DmCaughtUp { friend, count }`. Новые варианты добавить в конец. Существующие тесты сериализации событий — зелёные.
- [X] T021 [US1] `src-tauri/src/commands.rs`, `src-tauri/src/dto.rs`, `src-tauri/src/main.rs`:
  - команды `friend_code_create`, `friend_code_list`, `friend_code_revoke`, `friend_add`, `friend_pending`, `friend_pending_cancel`, `friend_list`, `friend_rename`, `friend_remove` по contracts/ipc.md, зарегистрировать в `invoke_handler`;
  - проброс событий `friend://update`, `friend://removed`, `friend://pending`, `room://delivered`;
  - `FriendDto`, `FriendCodeDto`, `FriendAddResult`, `FriendRedeemDto`.
- [X] T022 [P] [US1] `ui/src/lib/api.ts` и `ui/src/lib/mockApi.ts`: типы и вызовы по contracts/ipc.md; `RoomEventDto.dm: string | null`, `delivered: boolean | null`. Мок: два друга, личка с историей, код, ожидающий код.
- [X] T023 [P] [US1] `ui/src/lib/errors.ts`, `ui/src/locales/ru.json`, `ui/src/locales/en.json`: тексты ошибок из contracts/ipc.md и все новые надписи раздела «Друзья» (FR-019).
- [X] T024 [US1] `ui/src/lib/stores/friends.ts`:
  - стор списка друзей, применение `friend://update`/`friend://removed`/`friend://pending`;
  - отображаемое имя `alias ?? nickname`, при совпадении ников у двух друзей добавляется `· short_id`;
  - сортировка: онлайн → непрочитанные → имя.

  `ui/src/lib/stores/rooms.ts`: события с `dm !== null` не меняют список и счётчики комнат (`applyRoomEventToRoomList`).
- [X] T025 [P] [US1] Тесты `ui/src/lib/stores/friends.test.ts` (применение событий, одинаковые ники, сортировка) и дополнение `ui/src/lib/stores/rooms.test.ts` (событие лички не влияет на комнаты).
- [X] T026 [US1] `ui/src/routes/Friends.svelte`:
  - список друзей;
  - «Добавить друга» с вкладками «Создать код» (код, «Скопировать», срок, «Отозвать») и «У меня есть код» (поле, ошибки с подсказками, статус «Ожидаем, когда друг будет в сети» и «Отменить»);
  - клик по другу открывает личку.

  `ui/src/lib/Sidebar.svelte` — пункт «Друзья»; `ui/src/App.svelte` — маршрут.
- [X] T027 [US1] `ui/src/routes/RoomView.svelte`, режим лички (проп `dm`):
  - заголовок = имя друга и статус;
  - нет ID, «Скопировать ID», «Покинуть» и лимита участников;
  - у своих сообщений метка «не доставлено» или «доставлено» по `delivered` и `room://delivered`.

**Checkpoint**: US1 работает сама по себе: два профиля дружат и переписываются; `cargo test -p qbl-core --test friends` (T012–T014) зелёный.

---

## Phase 4: User Story 2 — Онлайн-статус и непрочитанные (P2)

**Goal**: статус друга, счётчики непрочитанных у друга и у раздела, уведомления, переподключение.

**Independent Test**: quickstart №9 (счётчик и `DmCaughtUp`) и тест статуса ниже; вручную шаг 4.

- [X] T028 [P] [US2] `crates/qbl-core/tests/friends.rs`:
  - статус: B онлайн → `friend_list` у A `online = true` ≤ 1 мин (с `debug_set_presence_ttl` для ускорения);
  - B закрыт → `false` после TTL;
  - непрочитанные: 3 сообщения → `unread_count = 3`, `room_mark_read("dm-…")` → 0;
  - `Join` в счёт не идёт;
  - опоздавшее сообщение с меньшим lamport увеличивает счётчик;
  - переподключение: разорвать gossip (хук `debug_drop_neighbors`) → в течение 30 с друг снова онлайн без `NeighborUp`-инициатора.
- [X] T029 [US2] `crates/qbl-core/src/room/mod.rs`:
  - в `ingest` для лички: новое событие друга `Chat`/`FileShared` → `DmRecord.unread += 1` (research R8);
  - `mark_read` для лички → `unread = 0`;
  - `on_presence` и истечение presence в личке → `CoreEvent::FriendUpdate`; смена ника → `FriendRecord.nickname` (FR-004 AS4);
  - после catch-up, принёсшего N > 0 новых `Chat`, → `CoreEvent::DmCaughtUp { friend, count: N }`;
  - DTO события лички получает поле `live: bool`: `true` — пришло по gossip.
- [X] T030 [US2] `crates/qbl-core/src/room/mod.rs`, тик:
  - для каждой лички, пока друг не в `online()`, раз в 30 с `sender.join_peers(vec![friend])`; если `sender` нет — `subscribe(secret, [friend] + room_peers)`;
  - раз в 5 мин пробный catch-up.
- [X] T031 [US2] `src-tauri/src/main.rs`, уведомления лички:
  - `room://event` с `dm` и `live = true` и `Chat` → заголовок = `alias ?? nickname` друга (из `friend_list`), без проверки «старше 120 с»;
  - `DmCaughtUp` → одно уведомление «N новых сообщений» от друга;
  - общая настройка `notifications`, окно в фокусе → без уведомления;
  - `notify_room_message` для комнат не менять.
- [X] T032 [US2] `ui/src/routes/Friends.svelte` и `ui/src/lib/Sidebar.svelte`: точка «в сети / не в сети», счётчик у друга, общий счётчик у пункта «Друзья». Открытие лички вызывает `room_mark_read`.

**Checkpoint**: статус и счётчики видны, офлайн-сообщения дают одно сводное уведомление.

---

## Phase 5: User Story 3 — Файлы в личке (P2)

**Goal**: файлы в личке как в комнате.

**Independent Test**: тест ниже; вручную шаг 3 (файл ≥ 1 ГБ, сверка хеша).

- [X] T033 [P] [US3] `crates/qbl-core/tests/friends.rs`:
  - A `room_share_file("dm-…", файл 8 МБ)` → у B `room_files` содержит файл → `room_download_file` → байты совпадают;
  - A `room_remove_file` → у обоих файла нет, скачанная копия у B остаётся;
  - B не может удалить файл A.
- [X] T034 [US3] `crates/qbl-core/src/room/mod.rs` (`Node::room_share_file`/`room_download_file`/`room_files`/`room_remove_file`): проверить, что команды работают с `dm-…` через `joined()`, а bootstrap загрузки включает друга. `FileShared` больше 4 КБ доходит через `Nudge` (покрыто T013).
- [X] T035 [US3] `ui/src/routes/RoomView.svelte`: в режиме лички вкладка файлов как в комнате. Статус загрузки «Отправитель не в сети» в личке подписан «Друг не в сети» (ключ локали в `ru.json`/`en.json`).

**Checkpoint**: файлы ходят в обе стороны.

---

## Phase 6: User Story 4 — Удалить друга (P3)

**Goal**: локальное удаление, баннер «удалил вас» у второй стороны, повторная дружба.

**Independent Test**: quickstart №10–№12.

- [X] T036 [P] [US4] `crates/qbl-core/tests/friends.rs`:
  - №10: A удаляет онлайн-B → у A нет друга, лички и событий (`room_events` с префиксом пуст); у B `removed_by_peer`, `room_send` → `FriendRemoved`;
  - №11: B офлайн при удалении → включается → `removed_by_peer` через pull → `Unknown`;
  - №12: повторная дружба кодом от A и (отдельный прогон) кодом от B → `removed_by_peer = false`, переписка работает, история вернулась к A.
- [X] T037 [US4] `crates/qbl-core/src/room/sync.rs`: на клиенте ответ `ServerMsg::Unknown` → новый внутренний `PullError::Unknown` (формат кадров не меняется). Существующие вызовы трактуют `Unknown` как `Failed`, кроме лички.
- [X] T038 [US4] `crates/qbl-core/src/friend/mod.rs`:
  - `remove(id)` (research R7):
    1. `proto::notify_removed` best-effort, 5 с;
    2. `rooms.close_dm`;
    3. `store.delete_dm(secret)`;
    4. удалить `FriendRecord` и коды `Redeemed { by: id }`;
    5. `CoreEvent::FriendRemoved`.
  - `on_removed(remote_id)` и `PullError::Unknown` от узла друга → `removed_by_peer = true` → `FriendUpdate`.
  - `rooms.publish_event` в личке с `removed_by_peer` → `CoreError::FriendRemoved`.
  - `rename(id, alias)`: `alias` «≤ 64», пустая строка → `None`.
- [X] T039 [US4] `ui/src/routes/Friends.svelte`: «Удалить из друзей» с подтверждением, «Переименовать». `ui/src/routes/RoomView.svelte`: баннер «Пользователь удалил вас из друзей», поле ввода отключено.

**Checkpoint**: все истории работают независимо.

---

## Phase 7: Polish & Cross-Cutting

- [X] T040 Прогнать `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `npm --prefix ui test`, `npm --prefix ui run check` (если есть) и исправить найденное.
- [ ] T041 Ручная проверка quickstart.md «Ручная проверка» шаги 1–6 на двух профилях (`$env:QBL_PROFILE="b"`), результаты — в отчёте.
- [X] T042 [P] `specs/001-p2p-file-share/contracts/ipc.md`: ссылка на `specs/004-friends-direct-messages/contracts/ipc.md` и поля `dm`/`delivered` в описании `RoomEventDto`.
- [X] T043 `README.md` (FR-020), последним:
  - в списке возможностей в начале — пункт **«Друзья и личка»**;
  - новый раздел `## Друзья и личка` после «Комнаты»:
    - как добавить друга (создать код → отправить → друг вставляет; код одноразовый, 7 дней, можно отозвать);
    - личка только для двоих и шифруется;
    - сообщения и файлы доходят, когда оба в сети («не доставлено» → «доставлено»);
    - статус и непрочитанные;
    - удаление (локально, у друга остаётся; снова — только новым кодом, история вернётся из копии друга);
    - код не публиковать открыто.

  Строку про устройство проекта дополнить `specs/004-friends-direct-messages/`.

---

## Dependencies & Execution Order

- **Setup (T001–T002)** → **Foundational (T003–T011)** → истории.
- **US1 (T012–T027)** — MVP, блокирует US2–US4: им нужны дружба и личка.
- **US2 (T028–T032)**, **US3 (T033–T035)**, **US4 (T036–T039)** независимы друг от друга после US1.
- **Polish (T040–T043)** — после всех историй; README (T043) — самым последним.

Внутри фаз:
- T007 → T015, T018;
- T008/T009 → T017;
- T016 → T017 → T018 → T019 → T021 → T026/T027;
- T037 → T038.

## Parallel Opportunities

- Foundational: T003/T004, T005/T006 и T002 параллельно; T007, T008, T009 — разные части, но T009 и T008 в одном файле, поэтому последовательно.
- US1: тесты T012–T014 пишутся параллельно с T015; UI T022, T023, T025 — параллельно с ядром после фиксации контракта.
- После US1: US2, US3, US4 можно вести параллельно (разные участки `room/mod.rs` и `friend/mod.rs` — осторожно с конфликтами, лучше последовательно при одном исполнителе).

## Implementation Strategy

1. **MVP** = Phase 1 + 2 + US1: друзья по коду, личка, надёжная доставка, UI. Проверка quickstart №1–№9, №13–№16.
2. Затем US2 (статус, счётчики, уведомления, переподключение) → US3 (файлы) → US4 (удаление).
3. Polish: полный прогон тестов, ручной quickstart, README.

## Phase 8: Convergence

- [X] T044 Distinguish a friend code pasted into «Открыть приглашение»: `Invite::decode` callers in crates/qbl-core (share open path) return a new `CoreError::FriendCodeInInviteField` (code appended at the end of the enum) for `qblf1…` text; add the code to ui/src/lib/api.ts, ui/src/lib/errors.ts and the ru/en `errors.*` keys with a hint "Это код друга — вставьте его в «Друзья → Добавить друга»" per FR-017 (partial)
- [X] T045 Add an integration test in crates/qbl-core/tests/friends.rs: a third node C that knows the DM secret (derived via test helper or exposed debug hook) is refused by `qbl/room-sync/1` admit on A and receives no DM events per FR-011, SC-005 (partial)
