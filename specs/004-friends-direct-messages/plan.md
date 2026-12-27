# Implementation Plan: Друзья и личные сообщения (личка)

**Branch**: `004-friends-direct-messages` | **Date**: 2026-12-27 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `/specs/004-friends-direct-messages/spec.md`

## Summary

Личка — это постоянная комната (тот же журнал подписанных событий, gossip-топик, `qbl/room-sync/1`, файлы по invite). Её секрет не передаётся по сети: он выводится из X25519 Диффи–Хеллмана ключей узлов пары, `RoomSecret = KDF(DH(мой, друга), pubkey_min, pubkey_max)` (research R1). Поэтому у пары ровно одна личка, встречные коды сходятся сами, а третий с кодом не получит ни ключ, ни доступ.

**Друзья.** Код друга `qblf…` несёт EndpointId создателя и одноразовый токен. Погашение идёт по новому ALPN `qbl/friend/1` (R2): создатель проверяет токен и срок, привязывает код к `remote_id` соединения, и оба создают запись друга и личку. Там же — `Removed` («удалил вас»).

**Личка поверх комнат.** В `Live` появляется поле `dm: Option<EndpointId>`. Оно ограничивает:
- `admit` (pull разрешён только другу);
- `admits` (авторы — только я и друг; `Meta`, `Leave`, `Release`, `Document` запрещены);
- `on_presence` (принимается только друг).

**Надёжная доставка** (R3–R5):
- водяной знак pull вместо окна `lamport − 200`;
- новый последний вариант `RoomMsg::Dm(DmMsg)` с `Ack` и `Nudge`;
- повтор `Nudge` для неподтверждённых событий;
- `join_peers([друг])` каждые 30 с, пока друг не в сети.

**Хранение.** Новые таблицы `friends`, `friend_codes`, `friend_redeems`, `dm_rooms`, `dm_unread`. `RoomRecord` и `rooms` не меняются (R6).

**UI.** Раздел «Друзья» и `RoomView` в режиме лички.

**README.** Раздел «Друзья и личка» — последним.

## Technical Context

**Language/Version**: Rust stable (edition 2024), TypeScript + Svelte 5

**Primary Dependencies**: существующие: iroh 1.7, iroh-gossip, iroh-blobs, redb 5, postcard, blake3, ed25519-dalek 3. X25519 берётся через `SigningKey::to_scalar_bytes` / `VerifyingKey::to_montgomery` / `MontgomeryPoint::mul_clamped` (curve25519-dalek 5.1 уже в дереве как зависимость ed25519-dalek). Новых крейтов нет.

**Storage**: redb `state.redb`, новые таблицы (см. [data-model.md](data-model.md)). События лички — в существующей `room_events` под ключом секрета лички.

**Testing**:
- `cargo test --workspace`: unit (DH и вывод секрета, формат кода, `admits`/`admit` лички, водяной знак) и in-process узлы (`RelayChoice::Disabled`, `MemoryRendezvous`) в `crates/qbl-core/tests/friends.rs`;
- `npm --prefix ui test`: стор друзей и фильтр комнат;
- ручной e2e на двух профилях — по [quickstart.md](quickstart.md).

**Target Platform**: Windows 10/11 x64 (приложение Tauri 2)

**Project Type**: desktop-app (ядро `qbl-core` + оболочка Tauri + UI Svelte)

**Performance Goals**:
- сообщение онлайн-другу ≤ 2 с;
- офлайн-сообщения доставлены ≤ 1 мин после встречи;
- статус «в сети» ≤ 1 мин, «не в сети» ≤ 3 мин (presence 60 с / TTL 150 с).

**Constraints**:
- gossip ≤ 4096 байт на сообщение: длинный текст и `FileShared` могут не пройти gossip и доходят через `Nudge` → pull;
- форматы 001–003 не меняются;
- старые базы открываются;
- без CI.

**Scale/Scope**: десятки друзей на пользователя; история лички — тысячи сообщений; 2 участника на личку.

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

`.specify/memory/constitution.md` не заполнен (шаблон), проектных гейтов нет. Общие принципы 001–003:
- логика в `qbl-core`, тестируется in-process без UI;
- новых крейтов нет;
- форматы прошлых версий не меняются, новые варианты enum'ов — только в конец, записи redb не меняются (совместимость закреплена тестами);
- сборки и тесты локальные, без CI.

**PASS** (до и после Phase 1).

## Project Structure

### Documentation (this feature)

```text
specs/004-friends-direct-messages/
├── spec.md
├── plan.md
├── research.md          # R1–R10
├── data-model.md
├── quickstart.md
├── contracts/
│   ├── formats.md       # код друга, qbl/friend/1, вывод секрета лички, RoomMsg::Dm
│   └── ipc.md           # friend_* команды, FriendDto, friend://*, изменения RoomEventDto
├── checklists/requirements.md
└── tasks.md             # /speckit-tasks
```

### Source Code (repository root)

```text
crates/qbl-core/
├── src/
│   ├── friend/
│   │   ├── mod.rs        # НОВЫЙ: Friends (создание/погашение/отзыв кодов, список, удаление, переименование), Node API friend_*
│   │   ├── code.rs       # НОВЫЙ: FriendCodeV1, encode/decode `qblf…`, распознавание чужих форматов
│   │   ├── proto.rs      # НОВЫЙ: ALPN qbl/friend/1 (Redeem/Removed), handler и клиент
│   │   └── pair.rs       # НОВЫЙ: dm_secret(me, friend) — X25519 + KDF, отказ на нулевом DH
│   ├── room/
│   │   ├── mod.rs        # Live.dm; admit/admits/on_presence для лички; RoomMsg::Dm; водяной знак;
│   │   │                 #   Ack/Nudge/повтор; join_peers раз в 30 с; restore/list с учётом личек;
│   │   │                 #   room_leave запрещён для лички; RoomEventDto.dm
│   │   └── sync.rs       # без изменений формата (admit уже вызывается)
│   ├── store.rs          # таблицы friends, friend_codes, friend_redeems, dm_rooms, dm_unread
│   ├── events.rs         # CoreEvent::FriendUpdate / FriendRemoved
│   ├── error.rs          # FriendCode* ошибки
│   └── lib.rs            # регистрация ALPN qbl/friend/1, запуск Friends, тики
└── tests/friends.rs      # НОВЫЙ: сценарии quickstart §1–§7 in-process
src-tauri/src/
├── commands.rs           # friend_* команды
├── dto.rs                # FriendDto, FriendCodeDto
└── main.rs               # регистрация команд, события friend://*, уведомление лички (имя друга, сводное для догрузки)
ui/src/
├── lib/api.ts, lib/mockApi.ts, lib/errors.ts
├── lib/stores/friends.ts (+ friends.test.ts)   # НОВЫЙ
├── lib/stores/rooms.ts   # события с dm не попадают в список/счётчики комнат
├── lib/Sidebar.svelte    # пункт «Друзья» со счётчиком
├── routes/Friends.svelte # НОВЫЙ: список, «Добавить друга» (создать/ввести код), переименовать, удалить
├── routes/RoomView.svelte# режим лички: без ID/«Покинуть», статусы доставки, баннер «удалил вас»
├── App.svelte
└── locales/ru.json, en.json
README.md                 # раздел «Друзья и личка» + пункт в списке возможностей (последний шаг)
```

**Structure Decision**: новый модуль `qbl_core::friend` поверх существующего `room`. Транспорт, журнал, файлы и presence не пишутся заново. В `room` добавляется только режим лички: ограничения и надёжная доставка.

## Phasing (для tasks)

1. **Foundation** (блокирует всё):
   - `pair.rs` с unit-тестами (симметрия, разные пары, нулевой DH);
   - `code.rs` с unit-тестами;
   - таблицы store и тест «база прошлой версии открывается»;
   - `RoomMsg::Dm` последним вариантом и тест «декодер 003 пропускает `Dm`»;
   - `Live.dm`: `admit`, `admits`, `on_presence` и unit-тесты.
2. **US1 (MVP)**:
   - `proto.rs` (Redeem, идемпотентность по `remote_id`, срок, отзыв);
   - `Friends`: create, redeem, list и фоновое погашение при офлайн-создателе;
   - создание и restore лички (`dm_rooms`, `dm` до `subscribe`), водяной знак, фильтр `room_list`;
   - IPC, `Friends.svelte`, `RoomView` в режиме лички;
   - тесты: встречные коды, свой код, повтор, третий с кодом, потерянный ответ.
3. **US2**:
   - presence друга в `FriendDto`, `friend://update`;
   - `dm_unread` по факту получения (только `Chat`/`FileShared`);
   - `mark_read`;
   - Sidebar-счётчик;
   - уведомления (имя друга, сводное для догрузки);
   - `join_peers` раз в 30 с.
4. **Доставка** (часть US1/US2, отдельный блок задач):
   - `Ack`/`Nudge`, `friend_pending` статус, повтор;
   - тесты: офлайн > 200 сообщений с обеих сторон, 4000 символов кириллицы, потерянный `Ack`.
5. **US3 (файлы)**: файлы через существующие `room_share_file`/`room_download_file`. Проверка: `FileShared` > 4 КБ доходит через `Nudge`, статус «Друг не в сети».
6. **US4 (удаление)**:
   - `friend_remove`: `Removed` по ALPN best-effort, удаление лички и записей;
   - флаг `removed_by_peer` у второй стороны;
   - повторная дружба (сброс флага и водяного знака, pull до `Join`);
   - тесты в обе стороны.
7. **Polish**: подсказки «не то поле» (код ↔ ID комнаты ↔ invite), локали, quickstart целиком на двух профилях, README.

## Risks

| Риск | Влияние | Митигация |
|---|---|---|
| Событие > 4096 байт не проходит gossip | сообщение «висит» до переподключения | `Dm::Nudge` (малый) → pull; повтор, пока нет `Ack` (R4) |
| Окно догрузки `lamport − 200` | теряются офлайн-сообщения | водяной знак последнего успешного pull для лички (R3) |
| Обрыв или сон без `NeighborUp` | друг «не в сети», сообщения не идут | `join_peers([друг])` раз в 30 с, пока друг не онлайн (R5) |
| Потерян ответ на `Redeem` | код сожжён, дружбы нет | погашение идемпотентно для того же `remote_id` (R2) |
| Утечка кода до погашения | чужой станет другом | срок 7 дней, отзыв, одноразовость; у создателя видно, кто погасил (ник) |
| DH на ключе подписи | криптографическая гигиена | стандартная конверсия ed25519 → X25519 (как libsodium), KDF с контекстом и обоими pubkey; нулевой результат отвергается (R1) |
| Даунгрейд на 0.2.x | лички невидимы, данные не мешают | новые таблицы; `rooms` не трогается |
| `id_text` лички = её секрет | утечка через «Скопировать ID» | UI его не получает: `RoomDto` лички не отдаётся, в DTO лички нет `id_text` |

## Complexity Tracking

| Решение | Зачем | Почему не проще |
|---|---|---|
| Секрет лички из DH, а не случайный | одна личка на пару, встречные коды, никакой передачи секрета | случайный секрет требует согласования при гонках и может утечь вместе с кодом |
| Отдельный ALPN для кода | согласие на дружбу и «удалил вас» без общего топика | «просто комната на 2» best-effort: знающий ID входит (FR-011) |
| `RoomMsg::Dm` с `Ack`/`Nudge` | FR-013 «доставлено» и большие события | у комнат нет подтверждений, gossip режет > 4 КБ |
| Водяной знак вместо окна | SC-003 без потерь | окно 200 теряет длинные офлайн-переписки |
| Новые таблицы вместо полей в `RoomRecord` | старые базы читаются | postcard не самоописывающийся: новое поле ломает чтение |
