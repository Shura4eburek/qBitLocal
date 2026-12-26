# Quickstart: проверка документов и файлов по хешу

Роли: **ПК-И** — издатель, **ПК-З** — сид-зеркало (`qbl-seed --blobs`), **ПК-К** — клиент (второй ПК или второй профиль `QBL_PROFILE`), **Тел** — сид 003 в Termux (по желанию). Тестовый клиент — `crates/qbl-core/examples/channel_client.rs` с новыми подкомандами `doc` и `fetch`. Канал и ключ — из [002 quickstart](../002-update-channel/quickstart.md) §2.

## 0. Автотесты (локально)

```bash
cargo test -p qbl-core channel            # unit: SignedDoc, правило выбора, HaveSet/Bloom, фикстуры 002
cargo test -p qbl-core --test channel     # in-process: документы, fetch_blob по ступеням, совместимость
cargo test -p qbl-tools                   # CLI: doc seq/размер, --blobs
```

Ожидается: всё зелёное, включая подделки документов (SC-002), ступени источников (SC-003), отсутствие файлов после mismatch (SC-004), декодер 002 на `Announce`/`Document`.

## 1. Документ (ПК-И → ПК-К)

```bash
qbl-publish doc catalog catalog.json --channel $CH --key publisher.key    # doc: catalog seq=1 … replicated: <ПК-З>
channel_client doc --channel $CH --publisher $PK --kind catalog           # печатает seq=1 и содержимое; ждёт событий
qbl-publish doc catalog catalog2.json --channel $CH --key publisher.key   # seq=2
```

Ожидается: клиент печатает `Document { kind: catalog }` ≤ 60 с, содержимое = `catalog2.json` (SC-001). `--seq 1` → код 3. Файл 5 МБ → код 3 с подсказкой.

Издатель офлайн: закрыть `qbl-publish`, стереть данные клиента, запустить клиент снова → `seq=2` приходит от ПК-З.

## 2. Файлы по хешу

```bash
qbl-seed run --config seed.toml --blobs D:/mods          # ПК-З; журнал blobs.scan files=3 …
qbl-publish hash D:/mods/*                              # blake3 size path
channel_client fetch --hash <H> --size <S> --dest out.bin --url https://<git-host>/<file>
```

| Прогон | Онлайн | Ожидается (`source` в прогрессе/журнале) |
|---|---|---|
| а | ПК-З + второй клиент с файлом (`provide`) | `mirror` |
| б | только второй клиент | `peer` |
| в | никого | `url` |
| г | никого, `--url` на другой файл | `HashMismatch`, ни `out.bin`, ни `out.bin.qbl-part` (SC-004) |

Добавить файл в `D:/mods` → через ≤ 60 с `blobs.scan added=1`, файл скачивается с зеркала. 100 МБ с ПК-З в LAN ≤ 1 мин (SC-006).

## 3. Совместимость с 002 (SC-005)

```bash
git worktree add ../qbl-002 38fda90 && cargo build --release -p qbl-tools -p qbl-core --examples --manifest-path ../qbl-002/Cargo.toml
```

В том же канале: издатель 003 публикует документ и версию; `channel_client` и `qbl-seed` из `../qbl-002` видят версию, качают, хеш совпадает; в их журнале нет ошибок/паник; клиент 003 видит узел 002 онлайн как участника без файлов. Сиды 002 документы не хранят — для сценария «издатель офлайн» в канале нужен сид 003.

## 4. Много хешей (SC-007)

`qbl-seed --blobs` с папкой из 1000 мелких файлов: клиент находит зеркало источником файла ≤ 2 мин после старта (`HaveSet` = Bloom).

## Прогоны

### 2026-12-26, ПК (Windows 11), один ПК, роли — отдельные процессы с разными `--data-dir`, публичные реле n0

| § | Результат |
|---|---|
| 1 | ✅ `doc catalog` seq=1 → `replicated: <сид>`; клиент печатает seq=1, затем `Document { kind: catalog }` и seq=2 с содержимым `catalog2.json`. `--seq 1` → код 3 («seq 1 is not above the latest 2»); файл 5,3 МБ → код 3 с подсказкой про `--blobs`. Издатель офлайн, новый клиент с пустыми данными → seq=2 (в канале сид-зеркало и первый клиент). |
| 2 | ✅ (а) `source=Mirror` — файл из подпапки, байты совпали; (в) сид остановлен, `source=Url` (локальный http) — совпали; (г) `--url` на чужой файл → ошибка несовпадения хеша, ни `g.bin`, ни `g.bin.qbl-part`. Новый файл в папке → `blobs.scan added=1` через 26 с. (б) `peer` вручную не прогонялся — в тестовом клиенте нет `provide`; покрыт автотестами `channel_blobs`. 100 МБ (SC-006) не замерялось. |
| 3 | ✅ Сид и `channel_client` из 38fda90 (worktree): сид 002 `release.verified 1.0.0`, клиент 002 скачал `app.zip`, BLAKE3 совпал; документ seq=3 публиковался при сиде 002 онлайн — паник и ошибок декодирования в журналах 002 нет (предупреждения `accepting failed: authentication failed` есть и у узлов 003 — шум iroh на одном ПК). `qbl-publish status` (003) видит 3 узла онлайн, включая сид 002. |
| 4 | ✅ Сид с 1000 файлами по 260 Б: клиент скачал файл с зеркала (`source=Mirror`) через 22 с после старта (Bloom, > 256 хешей). |
| Тел | ⏭ не прогонялся (по решению владельца — только ПК). |
