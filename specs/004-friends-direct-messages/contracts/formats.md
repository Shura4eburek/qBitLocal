# Contract: форматы 004

Форматы 001–003 (`InviteV1`, `RoomSecret`, `RoomMsg::{Event, Presence, Announce}`, `Body`, `qbl/room-sync/1`, `qbl/hello/2`) не меняются.

## Код друга

```text
qblf1 + base32-lowercase-nopad(postcard(FriendCodeV1))

FriendCodeV1 {
  version: u8 = 1,
  creator: iroh::EndpointAddr,   // id + relay url + прямые адреса (≤ 4)
  token: [u8; 16],
  expires_at: u64,               // unix-секунды; подсказка для получателя, решает создатель
}
```

- Разбор: без учёта пробелов и регистра, префикс `qblf1` обязателен.
- Ошибка разбора → `FriendCodeInvalid`.
- `classify(text)`:
  - `qblf1…` → `Friend`;
  - начинается с `qbl1` или `qbl://` → `Invite`;
  - разбирается `RoomSecret::parse` → `Room`;
  - иначе → `Unknown`.

## ALPN `qbl/friend/1`

Один bi-stream. Кадр = `u32 LE длина` + postcard, длина ≤ 4096, тайм-аут шага 10 с.

```text
enum FriendReq {
  Redeem { version: u16 = 1, token: [u8;16], nickname: String /* ≤ 64 */ },
  Removed,
}
enum FriendResp {
  Accepted { nickname: String },
  Used, Expired, Revoked, Unknown,
  Ok,
}
```

- `Redeem`: личность клиента = `conn.remote_id()`.
  - `Active` и `now < expires_at` → `Redeemed{by=remote_id}` + `FriendRecord` + личка → `Accepted`;
  - `Redeemed{by=remote_id}` → снова `Accepted`;
  - `Redeemed{by≠remote_id}` → `Used`;
  - нет записи → `Unknown`.
- `Removed`: если `remote_id` — друг, ставится `removed_by_peer = true` → `Ok`. Иначе тоже `Ok`, без изменений.

## Секрет лички

См. [data-model.md](../data-model.md#вывод-секрета-лички-friendpairrs). Из секрета, как у комнат, выводятся `topic_id`, `room_key` и proof для `qbl/room-sync/1`. Rendezvous-запись для личек не публикуется.

## `RoomMsg::Dm` (последний вариант, индекс 3)

```text
enum RoomMsg { Event(..), Presence{..}, Announce(..), Dm(DmMsg) }
enum DmMsg {
  Nudge,
  Ack { ids: Vec<[u8;32]> /* ≤ 64 */, through: Option<EventKey> },
}
```

- Принимается только в топике лички. Отправитель сообщения — друг: это проверяется по ключу комнаты, который знают только двое.
- Узел 003 не декодирует `Dm` и пропускает сообщение (тест-фикстура, как в 003 для `Announce`).

## Правила событий в личке

| Тело | В личке |
|---|---|
| `Chat`, `Join` | да, автор ∈ {я, друг} |
| `FileShared` | да, автор ∈ {я, друг} |
| `FileRemoved` | да, только автор файла |
| `Meta`, `Leave`, `Release`, `Document` | отклоняется |

`qbl/room-sync/1` для топика лички: `admit` пропускает только `client == friend`, иначе `RoomFull` (тот же ответ, формат не меняется). Узел, у которого лички нет, отвечает `Unknown`: у клиента это `PullError::Unknown`, внутренний вариант (R7).
