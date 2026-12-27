# Contract: Tauri IPC — друзья (дополнение к specs/001-p2p-file-share/contracts/ipc.md)

## Новые команды

| Команда | Вход | Выход |
|---|---|---|
| `friend_code_create` | — | `FriendCodeDto` |
| `friend_code_list` | — | `FriendCodeDto[]` (свои активные коды) |
| `friend_code_revoke` | `{ token }` | — |
| `friend_add` | `{ code }` | `FriendAddResult` |
| `friend_pending` | — | `FriendRedeemDto[]` (введённые коды, ждущие создателя) |
| `friend_pending_cancel` | `{ creator }` | — |
| `friend_list` | — | `FriendDto[]` |
| `friend_rename` | `{ endpoint_id, alias \| null }` | `FriendDto` |
| `friend_remove` | `{ endpoint_id }` | — |

Сообщения, файлы, presence и прочитанное в личке идут через существующие `room_messages`, `room_send`, `room_share_file`, `room_download_file`, `room_remove_file`, `room_files`, `room_presence`, `room_mark_read` с `id = FriendDto.dm_id` (`dm-<endpoint_id>`). `room_leave` и `room_join` с таким id возвращают ошибку. `room_list` лички не содержит.

## DTO

- `FriendCodeDto { token, text, created_at, expires_at }`: `text` = `qblf1…` для копирования.
- `FriendAddResult = { status: "added", friend: FriendDto } | { status: "pending", creator, nickname: null }`.
- `FriendRedeemDto { creator, added_at, last_error | null }`.
- `FriendDto { endpoint_id, short_id, nickname, alias | null, online, unread_count, removed_by_peer, added_at, dm_id }`:
  - `short_id` — первые 6 символов `endpoint_id`, различает одинаковые ники;
  - отображаемое имя = `alias ?? nickname`.
- `RoomEventDto` получает новые поля:
  - `dm: string | null` — `endpoint_id` друга, `null` у событий комнат;
  - `delivered: boolean | null` — только для своих событий лички.

## Ошибки (`AppError.code`, новые)

| Код | Текст (ru) |
|---|---|
| `FriendCodeInvalid` | «Неверный код друга» |
| `FriendCodeOwn` | «Это ваш собственный код» |
| `FriendCodeUsed` | «Код уже использован или недействителен» |
| `FriendCodeExpired` | «Код просрочен, попросите новый» |
| `FriendCodeRevoked` | «Код отозван, попросите новый» |
| `FriendCodeInRoomField` | «Это код друга — вставьте его в «Друзья → Добавить друга»» |
| `RoomIdInFriendField` | «Это ID комнаты — вставьте его в «Присоединиться к постоянной комнате»» |
| `InviteInFriendField` | «Это приглашение к раздаче — откройте его через «Открыть приглашение»» |
| `FriendRemoved` | «Пользователь удалил вас из друзей» |

## События (Rust → UI)

| Событие | Payload | Когда |
|---|---|---|
| `friend://update` | `FriendDto` | добавлен, сменились ник, онлайн, непрочитанные или `removed_by_peer` |
| `friend://removed` | `{ endpoint_id }` | удалён локально |
| `friend://pending` | `FriendRedeemDto[]` | изменился список ожидающих кодов |
| `room://event` | `RoomEventDto` с `dm` | событие лички; `delivered` меняется отдельным `room://delivered` |
| `room://delivered` | `{ id: dm_id, event_ids: string[] }` | своё событие лички подтверждено другом |

Уведомления (оболочка):
- `Chat` лички по gossip → заголовок = имя друга;
- `DmCaughtUp { friend, count }` → одно уведомление «N новых сообщений»;
- настройка `notifications` общая с комнатами.
