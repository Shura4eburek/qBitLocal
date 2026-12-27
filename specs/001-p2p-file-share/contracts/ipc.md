# Contract: Tauri IPC (UI ↔ Rust)

Все команды возвращают `Result<T, AppError>`; `AppError { code: string, message: string }` (коды: `InvalidInvite`, `NotFound`, `DiskFull`, `RoomFull`, `RoomNotFound`, `Io`, `Network`, `Internal`, `Cancelled`).

## Commands
| Команда | Вход | Выход |
|---|---|---|
| `share_create` | `{ path }` | `ShareDto` после хеширования; пока идёт — прогресс `transfer://progress` с id `pending:<путь>`; отмена → ошибка `Cancelled` |
| `share_cancel_create` | `{ path }` | `bool` — отменяет хеширование раздачи из `path` |
| `share_list` | — | `ShareDto[]` |
| `share_pause` / `share_resume` / `share_stop` | `{ id }` | — |
| `share_invite` | `{ id }` | `{ text }` |
| `share_save_invite` | `{ id, path }` | — |
| `invite_inspect` | `{ text }` | `InvitePreviewDto { name, size, files: FileEntry[] }` |
| `download_start` | `{ text, target_dir?, selected? }` | `DownloadDto` |
| `download_list` | — | `DownloadDto[]` |
| `download_pause` / `download_resume` / `download_remove` | `{ id, delete_files? }` | — |
| `download_open_folder` | `{ id }` | — |
| `peers_of` | `{ id }` | `PeerDto[]` |
| `peers_watch` | `{ id: string \| null }` | — (какая раздача/загрузка открыта в UI; для неё `peers://update` раз в 1 с, `null` — ни одной) |
| `room_create` | `{ name, member_limit? }` | `RoomDto` (с `id_text`) |
| `room_join` | `{ id_text }` | `RoomDto` |
| `room_list` | — | `RoomDto[]` |
| `room_leave` | `{ id }` | — |
| `room_messages` | `{ id, before?, limit }` | `RoomEventDto[]` |
| `room_send` | `{ id, text }` | `RoomEventDto` |
| `room_share_file` | `{ id, path }` | `RoomEventDto` |
| `room_download_file` | `{ id, root_hash, target_dir? }` | `DownloadDto` |
| `room_remove_file` | `{ id, root_hash }` | `RoomEventDto` (только автор `FileShared`) |
| `room_files` | `{ id }` | `RoomFileDto[]` (актуальный список файлов комнаты, новые первыми) |
| `room_presence` | `{ id }` | `OnlinePeerDto[]` (кто онлайн сейчас, включая себя) |
| `room_mark_read` | `{ id }` | — (всё прочитано, `unread_count = 0`) |
| `settings_get` / `settings_set` | `Settings` | `Settings` |
| `identity_get` / `identity_set_nickname` | `{ nickname }` | `{ endpoint_id, nickname }` |
| `app_restart_required` | — | `boolean` (изменены `relay_url`/`use_dht` после запуска) |
| `app_restart` | — | — (перезапуск приложения) |
| `net_status` | — | `{ online, relay_url, home_relay, direct_addrs_count }` |

## Events (Rust → UI)
| Событие | Payload | Частота |
|---|---|---|
| `transfer://progress` | `{ id, kind: share|download, state, done, total, down_rate, up_rate, eta_s, peers }[]` | батч раз в 500 мс |
| `transfer://state` | `{ id, state, error? }` | на изменение |
| `peers://update` | `{ id, peers: PeerDto[] }` | раз в 1 с для раздачи из `peers_watch` |
| `room://event` | `RoomEventDto` | на событие |
| `room://presence` | `{ id, online: {endpoint_id, nickname}[] }` | на изменение |
| `app://open-invite` | `{ text }` | двойной клик по .qbl / qbl:// |
| `net://status` | как `net_status` | на изменение |

## Notes (US2)
- `PeerDto { endpoint_id, nickname|null, conn_type: Direct|Relay|Mixed|None, rtt_ms|null, down_rate, up_rate, progress: 0..1|null, state: Active|Queued|Idle }`. Для раздачи — получатели (Queued = ждёт слота в очереди `max_peers_per_share`), для загрузки — источники (отправитель и сидеры роя).
- `DownloadDto.queuePos: number|null` — позиция в очереди у источника, когда `state = Queued` (все источники заняты, лимит соединений).
- Остановка раздачи (`share_stop`) рассылает рою подписанный `Stopped`: сидеры перестают отдавать, у получателей файлы остаются.

## Notes (US3)
- `RoomDto { id, id_text, name, member_limit, unread_count, online_count }`. `id` — непрозрачный ключ комнаты для команд; `id_text` — ID для копирования (`qbl-xxxxxx-xxxxxx-…`), его вводят в «Присоединиться».
- `RoomEventDto { id, room, author, author_nickname?, lamport, wall_time, mine, body, dm, delivered, live }`. `dm`/`delivered` — личка (specs/004-friends-direct-messages/contracts/ipc.md), у комнат `null`; `live` — событие пришло по gossip:
  - `id` — непрозрачный курсор (уникален, порядок событий = порядок курсоров); его передают в `room_messages.before` для подгрузки старых;
  - `room` = `RoomDto.id`; `author` — EndpointId; `wall_time` — unix-секунды; `mine` — автор я;
  - `body` (по полю `type`): `{type:"Chat", text}` · `{type:"FileShared", root_hash, name, size, file_count}` · `{type:"FileRemoved", root_hash}` · `{type:"Meta", name, member_limit}` · `{type:"Join", nickname}` · `{type:"Leave"}`.
- `room_messages { id, before?, limit }` → события по возрастанию (самые новые — последние); без `before` — последние `limit`.
- `RoomFileDto { root_hash, name, size, file_count, author, author_nickname?, wall_time, mine, download_id? }` — `download_id` есть, если файл уже скачивается/скачан (= `DownloadDto.id`).
- `room://event` приходит и для своих событий (после `room_send`), UI дедуплицирует по `id`.
- Ошибки входа: `RoomNotFound` («Комната не найдена или никого нет онлайн»), `RoomFull` («Комната заполнена»). Лимит участников: 2–50, по умолчанию 20; имя 1–64 символа; текст ≤ 4000.

## Notes (US4)
- `Settings` (snake_case): `autostart, start_minimized, close_to_tray, download_dir, download_limit_kbps (0 = без лимита), upload_limit_kbps (0 = без лимита), max_connections_total (1–1000), max_peers_per_share (1–64), idle_disconnect_min (1–120), relay_url (null = публичные relay n0; http(s) URL), use_dht, theme (system|light|dark), language (ru|en), notifications, keep_seeding_after_complete, onboarded`.
- `settings_set` проверяет значения (ошибка `Internal` с текстом «invalid settings: …»), сохраняет и сразу применяет: лимиты скорости и соединений, idle, тему/язык (UI), автозапуск (включает/выключает запуск при входе с `--minimized`). `relay_url` и `use_dht` вступают в силу после перезапуска: UI после сохранения вызывает `app_restart_required` и предлагает «Перезапустить» (`app_restart`).
- `onboarded = false` → при старте показывается онбординг (ник и папка загрузок); по завершении UI сохраняет `onboarded = true`.
- Трей: «Открыть», «Пауза всего / Продолжить всё», «Выход». `close_to_tray` — закрытие окна прячет его в трей; `start_minimized` — при автозапуске окно не показывается.

## Друзья и личка (004)

Команды `friend_*`, события `friend://*` и `room://delivered`, id личек `dm-<endpoint_id>` — в [specs/004-friends-direct-messages/contracts/ipc.md](../../004-friends-direct-messages/contracts/ipc.md).
