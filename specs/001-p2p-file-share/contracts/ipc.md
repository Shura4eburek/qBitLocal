# Contract: Tauri IPC (UI ↔ Rust)

Все команды возвращают `Result<T, AppError>`; `AppError { code: string, message: string }` (коды: `InvalidInvite`, `NotFound`, `DiskFull`, `RoomFull`, `RoomNotFound`, `Io`, `Network`, `Internal`).

## Commands
| Команда | Вход | Выход |
|---|---|---|
| `share_create` | `{ path }` | `ShareDto` (state Preparing, прогресс — событиями) |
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
| `settings_get` / `settings_set` | `Settings` | `Settings` |
| `identity_get` / `identity_set_nickname` | `{ nickname }` | `{ endpoint_id, nickname }` |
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
