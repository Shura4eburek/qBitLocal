# Data Model: Документы канала и файлы по хешу

Дополняет [002 data-model](../002-update-channel/data-model.md). Существующие сущности и записи 002 не меняются.

## DocV1 (подписанный заголовок документа)

| Поле | Тип | Правила |
|---|---|---|
| `channel` | `[u8; 32]` | topic id канала; ≠ topic → `reason=channel` |
| `kind` | `String` | 1..=32, `[a-z0-9._-]` |
| `seq` | `u64` | монотонный в пределах `kind` |
| `size` | `u64` | ≤ 4 194 304 |
| `blake3` | `[u8; 32]` | BLAKE3 содержимого |

Без меток времени (R1). `SignedDoc { payload = 0x01 ‖ postcard(DocV1), signature: [u8; 64] }`.
Производные: `body = blake3(payload)` (правило выбора), `doc_id = blake3(payload ‖ signature)` (дедупликация ретрансляций).

## Событие `Body::Document { kind, doc: SignedDoc }`

Последний вариант `Body` (индекс 7). Валидно только в канале; `kind == DocV1.kind`. В обычных комнатах отвергается явно.

## DocState (на канал × вид), таблица `channel_docs`

```text
current: Option<SignedDoc>   // содержимое скачано и сверено, отдаётся document(kind)
pending: Option<SignedDoc>   // заголовок принят, содержимое ещё качается
```

Переходы:

```text
заголовок H приходит:
  H хуже current (меньше seq, или равный seq и body ≤)  → отброс (body == → дубль)
  H хуже pending                                         → отброс
  иначе                                                  → pending = H, старт загрузки содержимого
загрузка содержимого pending:
  успех и BLAKE3/size совпали → current = pending, pending = None,
                                 старое событие заголовка удалено из журнала,
                                 ChannelEvent::Document { kind }, Announce
  неверные данные/нет источников → pending остаётся, повтор при новом Announce с этим DocRef
                                    или через 60 с
```

«Лучше» = `(seq, body)` лексикографически больше.

## AnnounceV1 (`RoomMsg::Announce`, последний вариант `RoomMsg`)

| Поле | Тип | Правила |
|---|---|---|
| `endpoint_id` | `[u8; 32]` | = отправитель |
| `mirror` | `bool` | |
| `docs` | `Vec<DocRef>` | ≤ 16; `DocRef { kind, seq, body: [u8;32], content: [u8;32] }` — только `current` |
| `have` | `HaveSet` | `Prefixes(Vec<[u8;8]>)` при ≤ 256 хешей, иначе `Bloom { k: u8, bits: Vec<u8> }`, ≤ 3072 байт |

Весь `seal(postcard(RoomMsg))` ≤ `max_content_size()`. Срок жизни — `PRESENCE_TTL`. Хранится в памяти `Live.announces: HashMap<EndpointId, (AnnounceV1, Instant)>`.

## ProvidedBlob (раздача), в памяти + таблица `channel_blobs`

```text
channel_blobs[blake3(path)] = { channel: [u8;16], path, size, mtime, hash }
provided: HashMap<Hash, { channels: Set<[u8;16]>, source: File(path, size, mtime) | Doc(tag) }>
```

Обслуживается, если пир соединения ∈ `online()` одного из `channels`.

## BlobFetch (одна операция `fetch_blob`)

```text
Local → Mirrors → Peers → Urls → Done | Failed(NoSources | HashMismatch | DiskFull | Cancelled | Io)
```

Источник, отдавший неверные данные, помечается плохим до конца операции. `HashMismatch` — если хотя бы один источник отдал неверные данные и остальные кончились; иначе `NoSources`.

## PublishedDoc (издатель), таблица `channel_pub_docs`

`channel ‖ kind → seq` — последний опубликованный с этого ПК номер (запасная проверка, если канал офлайн).
