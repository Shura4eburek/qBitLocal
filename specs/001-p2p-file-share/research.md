# Research: qBitLocal

## R1. Транспорт и NAT traversal

- **Decision**: `iroh` 1.x (QUIC, прямые соединения с hole punching, fallback на relay). Адресация по `EndpointId` (ed25519 public key). Discovery: n0 DNS/pkarr (по умолчанию) + mDNS для локальной сети. Relay: публичные n0 по умолчанию, `RelayMode::Custom` из настроек.
- **Rationale**: чистый Rust, без драйверов/админ-прав, шифрование TLS 1.3 из коробки, тип пути (direct/relay) доступен через `Endpoint::conn_type`/path watcher → индикатор FR-005.
- **Alternatives**: ZeroTier/libzt — нужен контроллер (Central API с лимитом устройств или свой), сырые биндинги, при `zerotier-one` — TAP-драйвер и админ-права. libp2p — тяжелее, хуже UX NAT traversal. Свой QUIC+STUN — слишком много работы.

## R2. Передача файлов, целостность, докачка, мульти-источник

- **Decision**: `iroh-blobs` (BLAKE3/bao verified streaming). Раздача = `HashSeq`-коллекция (`Collection`: имена → хэши). Хранилище — `FsStore`. Скачивание через `Downloader` с несколькими провайдерами (отправитель + другие получатели).
- **Rationale**: проверка целостности на каждом 16 KiB-чанке (FR-006), частичные блобы переживают перезапуск (FR-007), получатель отдаёт уже проверенные диапазоны другим (FR-008), выбор отдельных файлов коллекции (FR-011).
- **Огромные файлы без двойного места**: импорт у отправителя — `ImportMode::TryReference` (без копирования, данные читаются из исходного файла; изменение файла → ошибка раздачи, edge case). У получателя `FsStore` создаётся в `<папка загрузок>/.qbl-store` (тот же том), экспорт — `ExportMode::TryReference` (перемещение/ссылка вместо копии). Проверить на прототипе (T-spike).
- **Совместимость версий**: проверено `cargo tree -i iroh` — `iroh 1.7.0` + `iroh-blobs 0.105.0` + `iroh-gossip 0.103.0` разрешаются в одну версию `iroh`. Пиним эти версии.

## R3. Рой получателей (swarm)

- **Decision**: у каждой раздачи gossip-топик `topic = blake3("qbl/share" || root_hash)`. Получатель при старте подписывается, анонсирует себя (`Have{endpoint_id, bitfield-summary}`); `Downloader` получает список провайдеров = отправитель + анонсированные пиры. Сообщения топика зашифрованы ключом, выведенным из `root_hash` (знает только владелец приглашения).
- **Rationale**: без трекера, только через приглашение; `iroh-gossip` даёт HyParView/PlumTree с ограниченным активным видом — естественный лимит соединений.
- **Остановка раздачи (FR-010)**: отправитель публикует в топик `Stopped{root_hash}`, подписанный своим endpoint-ключом (его EndpointId есть в приглашении); получатели прекращают раздавать её рою и отклоняют новые запросы по этому хэшу, уже завершённые у них копии остаются у них.
- **Alternatives**: опрос всех пиров напрямую — хуже масштабируется; DHT — избыточно.

## R4. Постоянные комнаты: поиск участников по одному ID

- **Decision**: `RoomId` = 16 случайных байт (секрет), отображается как `qbl-` + base32 (≈30 символов). Из секрета выводятся (HKDF-BLAKE3):
  - `room_key` — симметричный ключ XChaCha20-Poly1305 для всех сообщений комнаты;
  - `topic_id` — gossip-топик;
  - `rendezvous_keypair` — ed25519-ключ pkarr-записи.
  Онлайн-участники периодически (каждые 30 мин, при входе/выходе) публикуют в pkarr (по умолчанию — только n0 pkarr relay по HTTPS; Mainline DHT — опция в настройках) подписанную запись со списком до 20 `EndpointId` онлайн-участников (зашифровано `room_key`). Новичок по ID: выводит ключ → резолвит запись → bootstrap gossip к этим пирам. Плюс локальный кэш известных участников.
- **Rationale**: вход только по ID, без центрального сервера и без зависимости от создателя (FR-016, FR-018). Размер записи pkarr ≤ 1000 байт → лимит 20 bootstrap-ID совпадает с лимитом комнаты по умолчанию.
- **Alternatives**: ID = секрет + EndpointId создателя — не работает без создателя; свой rendezvous-сервер — централизация.
- **Лимит участников (FR-020)**: best-effort без центрального узла — участники отклоняют `qbl/hello`/`room-sync` и не берут в gossip-вид новый EndpointId, если в presence уже ≥ `member_limit`; новичок получает `RoomFull`.
- **Риск**: n0 pkarr relay — внешний сервис (при недоступности — вход только через кэш известных пиров или DHT-опцию); Mainline DHT медленнее (секунды). Конкурентная публикация — «последний пишет», запись объединяется с кэшем; приемлемо.

## R5. Чат и синхронизация истории

- **Decision**: сообщения — `RoomEvent` (Chat/FileShared/FileRemoved/Join/Leave/Meta), подписаны ключом автора (endpoint key), зашифрованы `room_key`, ID = blake3(подписанного содержимого). Live-доставка — gossip broadcast. Догон истории — свой ALPN `qbl/room-sync/1`: запрос «события после (lamport, id)» к любому онлайн-участнику, ответ — поток событий; дедуп по ID. Хранение — `redb`.
- **Rationale**: SC-007 (≤ 2 с) — gossip; офлайн-догон (US3-AS4) — pull. Подписи не дают подделать автора.
- **Alternatives**: `iroh-docs` — CRDT key-value с полной синхронизацией, тяжелее и избыточен для append-only лога; отклонён ради простоты.

## R6. Лимиты скорости и соединений

- **Decision**: глобальные token-bucket (`governor`) на download и upload. Upload — через provider events `iroh-blobs` (throttle/permit на запрос/чанк) + обёртка над чтением; download — лимитер в цикле получения диапазонов. Соединения: provider-хук `ClientConnected` отклоняет сверх `max_connections_total`/`max_peers_per_share` с кодом «busy»; клиент показывает «В очереди» и повторяет с экспоненциальной задержкой (FR-012). Idle: QUIC `max_idle_timeout` 60 с + приложение закрывает соединения без трафика > 5 мин (FR-013).
- **Риск**: точное API throttling в текущей версии `iroh-blobs` проверить на spike; fallback — свой ALPN-провайдер поверх `iroh-blobs` API чтения.

## R7. Desktop-оболочка и UI

- **Decision**: Tauri 2 (стабильная 2.x; 3.0 в alpha — не берём) + Svelte 5 + Vite + TypeScript. Стили — CSS custom properties (`tokens.css`: цвет, отступы, радиусы, типографика, тени, motion) + тонкий набор примитивов (`Button`, `Card`, `Progress`, `Input`, `Toggle`, `Badge`). Иконки — Lucide (SVG). Шрифт — Inter (вшит).
- **Плагины**: `autostart`, `single-instance` (передача .qbl в запущенный экземпляр), `deep-link` (`qbl://`), `notification`, `dialog`, `opener`; трей — встроенный `tray-icon`.
- **Rationale**: Rust-бэкенд, малый размер (~10–15 МБ), WebView2 есть в Win10/11; токены → лёгкая замена на свою дизайн-систему (FR-026).
- **Alternatives**: egui/iced/Slint — красивый минимализм и последующая дизайн-система сложнее; Electron — тяжёлый.

## R8. Установщик

- **Decision**: NSIS, `installMode: currentUser` (без админа), WebView2 — `embedBootstrapper`. Ассоциация `.qbl` и протокол `qbl://` регистрируются в HKCU. Сборка локально `npm run tauri build`.
- **Rationale**: FR-024; CI не используется (лимит минут).

## R9. Хранилище состояния

- **Decision**: `redb` (`state.redb`) — раздачи, загрузки, комнаты, события, известные пиры; `settings.json` в `app_config_dir`; секретный ключ endpoint — `identity.key` в `app_data_dir` (стабильный EndpointId между запусками).
- **Alternatives**: SQLite — лишняя C-зависимость; sled — не поддерживается.

## R10. Тестирование

- **Decision**: `cargo test` для `qbl-core`: unit (форматы приглашений/ID, крипто, лимитеры), integration — 2–3 in-process `Endpoint` на localhost с `RelayMode::Disabled` (передача, докачка после разрыва, swarm, комната/синк). Ручной e2e по `quickstart.md` на двух машинах в разных сетях. Frontend — `vitest` для форматтеров/стор-логики, `svelte-check`.
