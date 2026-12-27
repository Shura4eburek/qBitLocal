# Data Model: Друзья и личка

Все записи — postcard в `state.redb`, новые таблицы. Существующие таблицы и записи (`rooms`/`RoomRecord`, `room_events`, `room_peers`, таблицы каналов) не меняются.

## FriendRecord — таблица `friends` (ключ: EndpointId друга, 32 байта)

| Поле | Тип | Описание |
|---|---|---|
| `endpoint_id` | `[u8; 32]` | постоянный идентификатор друга (ключ узла); единственная основа личности (FR-004) |
| `nickname` | `String` (≤ 64) | последний известный ник: из рукопожатия, `Presence`/`Join` лички |
| `alias` | `Option<String>` (≤ 64) | локальное имя (FR-008); в UI показывается вместо ника |
| `added_at` | `u64` | unix-секунды |
| `removed_by_peer` | `bool` | друг удалил нас (R7); отправка отклоняется |

Правила: одна запись на EndpointId. Свой EndpointId записью быть не может. Секрет лички не хранится, он выводится (`pair::dm_secret`).

## DmRecord — таблица `dm_rooms` (ключ: секрет лички, 16 байт)

| Поле | Тип | Описание |
|---|---|---|
| `friend` | `[u8; 32]` | EndpointId друга (обратная ссылка) |
| `joined_at` | `u64` | создание лички |
| `synced` | `Option<EventKey>` | водяной знак последнего полного pull у друга (R3) |
| `unread` | `u32` | непрочитанные `Chat`/`FileShared` друга (R8) |

Связь: `FriendRecord` 1 — 1 `DmRecord`, через `dm_secret(me, friend)`. События — в `room_events` с префиксом секрета.

## Pending — таблица `dm_pending` (ключ: секрет 16 + EventKey 40 = 56 байт, значение пустое)

Мои события лички без `Ack` от друга (R4). `delivered = mine && нет ключа в dm_pending`.

## FriendCodeRecord — таблица `friend_codes` (ключ: token, 16 байт)

| Поле | Тип | Описание |
|---|---|---|
| `token` | `[u8; 16]` | случайный одноразовый секрет кода |
| `created_at` | `u64` | |
| `expires_at` | `u64` | `created_at + 7 дней` (FR-005) |
| `state` | `Active \| Redeemed { by: [u8;32], at: u64 } \| Revoked` | |

Переходы состояния `state`:

```text
Active ──Redeem(remote_id, до expires_at)──► Redeemed{by}
   │                                         └─ повторный Redeem от того же by → Accepted (идемпотентно)
   ├──revoke──► Revoked
   └──now ≥ expires_at──► (считается Expired, запись удаляется при чистке)
```

`Redeemed` хранится до `expires_at` (идемпотентность), потом удаляется. При `friend_remove` удаляются коды, погашенные этим другом.

## FriendRedeem — таблица `friend_redeems` (ключ: EndpointId создателя, 32 байта)

| Поле | Тип | Описание |
|---|---|---|
| `code` | `String` | введённый код `qblf1…` |
| `added_at` | `u64` | |
| `last_error` | `Option<String>` | последний ответ (`Offline`, …) для UI |

Запись живёт, пока код не погашен: при `Accepted` она удаляется и создаётся дружба. При `Used`/`Expired`/`Revoked`/`Unknown` она тоже удаляется, а ошибка уходит в UI. Если `expires_at` прошёл, запись удаляется сама.

## In-memory: `Live.dm: Option<EndpointId>`

Есть только у личек. Ограничения:
- `admit` (pull разрешён только `client == friend`);
- `admits` (`author ∈ {me, friend}`, тело ∈ {`Chat`, `FileShared`, `FileRemoved` автора, `Join`});
- `on_presence` (принимается только `friend`).

`catch_up_after` = `DmRecord.synced`.

## Вывод секрета лички (`friend/pair.rs`)

```text
dh     = X25519(to_scalar_bytes(my_ed25519), to_montgomery(friend_ed25519)); dh ≠ 0³²
secret = blake3::derive_key("qbl dm v1 secret", dh ‖ min(me, friend) ‖ max(me, friend))[0..16]
```
