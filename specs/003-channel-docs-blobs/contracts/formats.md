# Contract: форматы 003

Дополняет [002 formats](../../002-update-channel/contracts/formats.md). Форматы 002 не меняются байт-в-байт.

## SignedDoc

```text
payload   = 0x01 ‖ postcard(DocV1 { channel: [u8;32], kind: String, seq: u64, size: u64, blake3: [u8;32] })
signature = ed25519_sign(publisher_sk, "qbl channel doc v1\0" ‖ payload)   // 64 байта
body      = blake3(payload)            // правило выбора при равном seq
doc_id    = blake3(payload ‖ signature) // дедупликация ретрансляций
```

Проверка (первое несоответствие → отказ, лог `doc.rejected reason=<…>`): `decode` → `format` (0x01) → `signature` → `channel` → `kind` (формат и равенство внешнему `kind`) → `limits` (`size ≤ 4 194 304`) → `stale` (не лучше current/pending). После загрузки содержимого: `size`, `blake3` → `content`.

## Событие канала

```text
Body::Document { kind: String, doc: SignedDoc }   // индекс варианта 7, после Release
```

Транспорт — как `Release`: gossip (`RoomMsg::Event`) и `qbl/room-sync/1`. В журнале — ≤ 1 событие `Document` на вид (вытесненное удаляется). Содержимое по событию не передаётся.

## RoomMsg::Announce

```text
enum RoomMsg { Event(SignedEvent) /*0*/, Presence { endpoint_id, nickname } /*1*/, Announce(AnnounceV1) /*2*/ }
AnnounceV1 { endpoint_id: [u8;32], mirror: bool, docs: Vec<DocRef>, have: HaveSet }
DocRef     { kind: String, seq: u64, body: [u8;32], content: [u8;32] }
HaveSet    = Prefixes(Vec<[u8;8]>) /*0*/ | Bloom { k: u8, bits: Vec<u8> } /*1*/
```

- Prefixes: первые 8 байт BLAKE3, при ≤ 256 хешах.
- Bloom: `m = 8·bits.len()` бит, `k` индексов `i_j = u32_le(hash[4j..4j+4]) mod m`, `j < k ≤ 8`.
- `seal(postcard(RoomMsg))` ≤ `GossipSender::max_content_size()`.
- Узел 002 не декодирует вариант 2 и пропускает сообщение. Узел 003 обрабатывает `Presence` как 002.
- Отправка: вместе с `Presence` (60 с, `NeighborUp`) и сразу при изменении `docs`/`have`. TTL 150 с.

## Раздача blob'ов канала

ALPN `iroh-blobs` (как 001). Обслуживаются хеши `provided` и содержимое `current` документов, только пирам из `online()` канала; иначе `AbortReason::Permission`. Raw-blob (не коллекция), хеш = BLAKE3 файла.

## Журнал (строки)

`doc.new kind=… seq=…`, `doc.rejected reason=…`, `doc.fetch.failed kind=… reason=…`, `blob.fetch hash=… source=mirror|peer|url`, `blob.mismatch hash=… source=…`, `blobs.scan files=… bytes=… added=… removed=…`.
