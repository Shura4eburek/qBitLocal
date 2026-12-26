# Data Model: Канал обновлений

## ChannelId

- 16-байтный секрет (тип `RoomSecret` из 001), текстовая форма как у ID комнаты.
- Канал — это комната 001 со своим внутренним секретом: `room = derive_key("qbl channel v1 secret", secret)[..16]` (`RoomSecret::channel_room()`). От `room` обычными правилами 001 выводятся gossip-топик, ключ шифрования сообщений и challenge room-sync, сид rendezvous. Поэтому топик и rendezvous канала не совпадают с комнатой, открытой по тому же ID.
- `channel_topic` (поле `channel` манифеста) — gossip-топик внутренней комнаты (`Channel::topic()`).

## PublisherKey

- Приватный: 32-байтный seed ed25519. Файл `publisher.key` (hex, одна строка) только на ПК издателя.
- Публичный: 32 байта, текстовая форма `qblpk1` + base32-lowercase. Зашивается в клиент и передаётся сиду.

## Manifest (ManifestV1)

| Поле | Тип | Правила |
|---|---|---|
| `channel` | `[u8; 32]` | == `channel_topic` открытого канала |
| `version` | String | валидный semver, ≤ 64 символов |
| `build_id` | String | ≤ 128 символов, информационное |
| `file_name` | String | 1..255 символов, без `/ \ :` и `..` |
| `size` | u64 | > 0, == размер единственного файла коллекции |
| `blake3` | `[u8; 32]` | == hash единственного файла коллекции |
| `collection_root` | `[u8; 32]` | root раздачи iroh-blobs |
| `notes` | String | ≤ 8000 символов |
| `published_at` | u64 | Unix-секунды, информационное (не порядок) |

- `SignedManifest { payload: Vec<u8> /* postcard(version byte 1 + ManifestV1) */, signature: [u8; 64] }`.
- Подпись: `ed25519(publisher, "qbl channel manifest v1\0" ‖ payload)`.
- `manifest_id = blake3(payload ‖ signature)` — ключ дедупликации.
- Валиден ⇔ декодируется, версия формата 1, подпись верна для pubkey канала, `channel` совпадает, все поля в пределах.

## ChannelRecord (redb, таблица `channels`)

| Поле | Описание |
|---|---|
| `id` | 16 байт секрета |
| `publisher` | 32 байта pubkey |
| `role` | `Client` / `Seed` / `Publisher` |
| `keep` | сколько версий держать в кэше (клиент 1, сид 3) |
| `highest` | `Option<(semver, manifest_id)>` — монотонно растёт |
| `last_published` | `Option<semver>` — только у издателя |
| `joined_at` | Unix-секунды |

Манифесты хранятся в общем журнале событий комнат (`append_room_event`) с ключом канала. В журнал попадают только валидные `Release`.

## Release (локальное состояние версии)

| Поле | Описание |
|---|---|
| `manifest_id` | ссылка на манифест |
| `download_id` | `collection_root` → существующий `DownloadRecord` |
| `cache_path` | `<data>/channels/<id>/releases/<version>/<file_name>` |
| `state` | см. ниже |

Состояния: `Known` → (`download`/авто у сида) → `Downloading` → `Verified` (в кэше, раздаётся) → `Pruned` (удалён из кэша, ушёл из роя).
`Downloading` → `Failed{HashMismatch|DiskFull|…}` → повтор возвращает в `Downloading`.

## ChannelEvent (для встраивания)

- `NewVersion(Manifest)` — валидный манифест с версией выше `highest`.
- `Sources { count }` — изменилось число онлайн-участников канала.
- `ReleaseState { version, state }` — переходы `Release`.

## DownloadProgress

`{ version, downloaded: u64, total: u64, bytes_per_sec: u64, sources: u32 }` — не чаще 2 раз/с (`ProgressBatcher` из 001).
