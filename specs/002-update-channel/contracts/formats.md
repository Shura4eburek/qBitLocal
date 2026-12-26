# Contract: форматы канала

Дополняет `specs/001-p2p-file-share/contracts/formats.md`.

## ID канала и ключ издателя

- ID канала — тот же формат, что у ID комнаты (16 байт, текстовая форма из 001). Производные значения — в [data-model.md](../data-model.md#channelid).
- Публичный ключ издателя: `qblpk1` + base32-lowercase(32 байта), без паддинга.
- `publisher.key`: 64 hex-символа (seed ed25519) и перевод строки.

## Событие канала

Транспорт — gossip-топик `channel_topic` и `qbl/room-sync/1` из 001, с ключом `channel_key`. Тело события в канале одно:

```text
Body::Release { manifest: SignedManifest }
```

Остальные варианты `Body` в канале отбрасываются при приёме и при sync. Для них `Release` невалиден. `presence` используется как в комнатах. Лимит участников канала — 50 (максимум из 001).

## SignedManifest

```text
payload   = 0x01 ‖ postcard(ManifestV1)
signature = ed25519_sign(publisher_sk, "qbl channel manifest v1\0" ‖ payload)   // 64 байта
id        = blake3(payload ‖ signature)
```

Порядок проверки (первое несоответствие → отказ, лог `release.rejected reason=<…>`):
1. `decode` (`reason=decode`);
2. версия формата `0x01` (`reason=format`);
3. подпись под pubkey канала (`reason=signature`);
4. `manifest.channel == channel_topic` (`reason=channel`);
5. пределы полей (`reason=limits`);
6. после загрузки метаданных коллекции: 1 файл, hash == `blake3`, size == `size` (`reason=collection`).

## Раздача архива

- Коллекция iroh-blobs из одного файла `file_name`, root = `collection_root`.
- Рой — `swarm.rs` из 001 (топик от `collection_root`). Отличия: `Msg::Stopped` и `hello::Reply::Stopped` для раздач канала игнорируются. Онлайн-участники канала (presence) добавляются в рой через `add_peers`.
- Догон журнала канала (`room-sync/1`) всегда идёт с `after: None`.
- Синтезированный `InviteV1` для `start_download`: `{root_hash: collection_root, name: file_name, total_size: size, file_count: 1, providers: ≤ 4 онлайн-участника канала (сначала автор события), created_at: published_at}`.
