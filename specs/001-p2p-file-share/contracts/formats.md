# Contracts: форматы и сетевые протоколы

## Invite (приглашение)
- Текст: `qbl1` + base32-lowercase(postcard(InviteV1)), без паддинга.
- Файл `<name>.qbl`: UTF-8, одна строка — тот же текст (открывается и как ссылка `qbl://invite/<text>`).
- `InviteV1 { root_hash: [u8;32], name: String, total_size: u64, file_count: u32, providers: Vec<EndpointAddr> (≤ 4), created_at: u64 }`
- Ошибки разбора: неизвестный префикс/версия → `InvalidInvite`; без падения.

## Room ID
- `qbl-` + base32-lowercase(16 байт секрета) с дефисами каждые 6 символов для читаемости; при вводе дефисы/пробелы/регистр игнорируются.
- Производные (HKDF-BLAKE3, context-строки): `"qbl room key v1"` → room_key, `"qbl room topic v1"` → topic_id, `"qbl room rendezvous v1"` → seed ed25519 для pkarr.

## ALPN
| ALPN | Назначение |
|---|---|
| `/iroh-bytes/4` (iroh-blobs) | передача блобов |
| `/iroh-gossip/1` (iroh-gossip) | топики раздач и комнат |
| `qbl/room-sync/1` | догон истории комнаты |
| `qbl/hello/1` | обмен ником/версией, отказ «busy» с позицией очереди |

## Gossip-сообщения (postcard, затем XChaCha20-Poly1305)
- Share-топик: `Have{endpoint_id, have_bytes}`, `Gone{endpoint_id}`, `Stopped{root_hash, signature}` (только от исходного отправителя) — ключ из `root_hash`.
- Room-топик: `Event(SignedRoomEvent)`, `Presence{endpoint_id, nickname}` (каждые 60 с) — ключ `room_key`.

## room-sync/1
Запрос: `SyncRequest{topic_id, after: Option<(lamport, id)>, limit ≤ 1000}` → ответ: поток `SignedRoomEvent` (зашифрованных), затем `End{more: bool}`. Перед запросом — challenge-response: сервер шлёт nonce, клиент отвечает `blake3_keyed(room_key, nonce || client_endpoint_id)`; без верного ответа — отказ. При presence ≥ member_limit и неизвестном клиенте — `RoomFull`.

## Pkarr rendezvous-запись
TXT `_qbl` = base64(encrypt(room_key, postcard(Vec<EndpointId> ≤ 20, updated_at))). TTL 30 мин. Публикация/резолв: n0 pkarr relay (HTTPS) по умолчанию; Mainline DHT — если включено `use_dht`.
