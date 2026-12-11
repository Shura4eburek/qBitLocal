# Data Model: qBitLocal

Хранилище: `redb` (`state.redb`), блобы — `iroh-blobs FsStore`, настройки — `settings.json`.

## Identity
| Поле | Тип | Правила |
|---|---|---|
| secret_key | ed25519 32 B | генерируется при первом запуске, файл `identity.key` |
| endpoint_id | public key | производное |
| nickname | string 1–32 | по умолчанию имя пользователя ОС |

## Share (раздача, исходящая)
| Поле | Тип | Правила |
|---|---|---|
| id | ShareId = root_hash (blake3 HashSeq) | уникален |
| name | string | имя файла/папки |
| source_path | path | существует при создании |
| total_size | u64 | |
| file_count | u32 | |
| created_at | timestamp | |
| state | `Preparing{progress}` → `Active` ⇄ `Paused` → `Stopped`; любое → `Error{reason}` | Stopped — финальное, тег блоба удаляется |
| uploaded_bytes | u64 | статистика |

## Download (входящая загрузка)
| Поле | Тип | Правила |
|---|---|---|
| id | root_hash | одно приглашение → одна загрузка (повторное открытие → существующая) |
| invite | Invite | |
| target_dir | path | проверка свободного места ≥ остаток |
| selected | set<file index> | по умолчанию все |
| state | `Queued` → `Connecting` → `Downloading` ⇄ `Paused` / `WaitingForPeers` → `Verifying` → `Exporting` → `Completed`; любое → `Error{reason}` | |
| downloaded_bytes, total_bytes | u64 | |
| seeding | bool | после завершения продолжает раздавать рою (по умолчанию true, пока приложение открыто) |

## Invite (переносимое, см. contracts/formats.md)
`version, root_hash, name, total_size, file_count, providers: [EndpointAddr], created_at`

## Peer (runtime, не хранится)
`endpoint_id, nickname?, conn_type: Direct|Relay|Mixed|None, rtt, down_rate, up_rate, progress?, state: Active|Queued|Idle`

## Room
| Поле | Тип | Правила |
|---|---|---|
| id | RoomSecret 16 B | производные ключи по R4 |
| name | string 1–64 | из последнего `Meta` события |
| member_limit | u8, по умолчанию 20, 2–50 | задаёт создатель (`Meta`) |
| created_by | endpoint_id | |
| joined_at | timestamp | |
| last_read | event id | для счётчика непрочитанных |
| known_peers | set<endpoint_id> (≤ 64, LRU) | bootstrap-кэш |

## RoomEvent (append-only лог)
| Поле | Тип |
|---|---|
| id | blake3(signed bytes) |
| room | RoomSecret ref |
| author | endpoint_id |
| lamport | u64 (max(seen)+1) |
| wall_time | timestamp |
| body | `Chat{text ≤ 4000}` / `FileShared{root_hash, name, size, file_count}` / `FileRemoved{root_hash}` / `Meta{name, member_limit}` (только создатель) / `Join{nickname}` / `Leave` |
| signature | ed25519 |

Правила: событие с неверной подписью или не расшифровываемое — отбрасывается; дедуп по id; порядок отображения — (lamport, wall_time, id). `FileRemoved` валиден только от автора `FileShared`.

## Settings
| Поле | По умолчанию |
|---|---|
| autostart | false |
| start_minimized | true |
| close_to_tray | true |
| download_dir | `~/Downloads/qBitLocal` |
| download_limit_kbps / upload_limit_kbps | 0 (без лимита) |
| max_connections_total | 100 |
| max_peers_per_share | 8 |
| idle_disconnect_min | 5 |
| relay_url | null (публичные n0) |
| use_dht (Mainline DHT для поиска комнат) | false |
| theme | system |
| language | ru |
| notifications | true |
| keep_seeding_after_complete | true |
