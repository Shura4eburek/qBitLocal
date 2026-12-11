# Implementation Plan: qBitLocal — P2P-обмен файлами и постоянные комнаты

**Branch**: `001-p2p-file-share` | **Date**: 2026-12-11 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `/specs/001-p2p-file-share/spec.md`

## Summary

Десктоп-приложение (Tauri 2 + Svelte 5) с Rust-ядром `qbl-core` поверх iroh: раздачи — коллекции `iroh-blobs` с verified streaming и докачкой, рой получателей — через gossip-топик раздачи, приглашение — `.qbl`-файл/`qbl://`-ссылка с хэшем и адресами провайдеров. Постоянные комнаты: ID = 16-байтный секрет → ключ шифрования, gossip-топик и pkarr-rendezvous (n0 pkarr relay по HTTPS, Mainline DHT — опция) для поиска онлайн-участников без зависимости от создателя; чат — подписанный append-only лог с догоном через `qbl/room-sync/1`. Лимиты скорости — token bucket, лимиты соединений — отказ «busy» + очередь на клиенте. UI на дизайн-токенах (CSS variables). Установщик NSIS per-user.

## Technical Context

**Language/Version**: Rust stable (1.100, edition 2024); TypeScript 5 + Svelte 5

**Primary Dependencies**: iroh 1.7.0, iroh-blobs 0.105.0, iroh-gossip 0.103.0 (совместимость проверена `cargo tree`), pkarr, tokio, redb, governor, postcard, serde, chacha20poly1305, blake3, data-encoding, tracing; Tauri 2.x + плагины autostart, single-instance, deep-link, notification, dialog, opener; Vite, Lucide

**Storage**: redb (`state.redb`), iroh-blobs FsStore, `settings.json`, `identity.key`

**Testing**: cargo test (unit + in-process integration на localhost), vitest, svelte-check; ручной e2e по quickstart.md

**Target Platform**: Windows 10/11 x64 (v1); код без Windows-only зависимостей в ядре

**Project Type**: desktop-app (Rust workspace: core-библиотека + Tauri-оболочка + web-UI)

**Performance Goals**: ≥ 80% канала при прямом соединении; UI 60 fps; прогресс-события ≤ 2/с

**Constraints**: idle ≤ 150 МБ ОЗУ, < 1% CPU; без админ-прав и драйверов; файлы до сотен ГБ без двойного занятия места (TryReference)

**Scale/Scope**: до 100 соединений, до 8 пиров на раздачу по умолчанию, комнаты до 20 (макс. 50) участников, ~8 экранов

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

`.specify/memory/constitution.md` не заполнен (шаблон) — проектных гейтов нет. Применены общие принципы: ядро как отдельная тестируемая библиотека без UI-зависимостей, минимум зависимостей, без CI (локальные сборки). **PASS** (до и после Phase 1).

## Project Structure

### Documentation (this feature)

```text
specs/001-p2p-file-share/
├── plan.md
├── research.md
├── data-model.md
├── quickstart.md
├── contracts/
│   ├── formats.md     # приглашения, Room ID, ALPN, gossip, pkarr
│   └── ipc.md         # Tauri commands/events
└── tasks.md           # /speckit-tasks
```

### Source Code (repository root)

```text
Cargo.toml                    # workspace
crates/qbl-core/
├── src/
│   ├── lib.rs                # Node: фасад ядра (запуск, shutdown, подписки)
│   ├── identity.rs           # ключ, ник
│   ├── net.rs                # Endpoint, relay, conn_type watcher, Router (ALPN)
│   ├── invite.rs             # InviteV1 encode/decode
│   ├── share.rs              # создание/управление раздачами (import TryReference)
│   ├── download.rs           # загрузки, multi-provider, export, докачка
│   ├── swarm.rs              # gossip-топик раздачи, Have/Gone
│   ├── limits.rs             # token buckets, лимит соединений, очередь, idle
│   ├── hello.rs              # qbl/hello/1
│   ├── room/
│   │   ├── mod.rs            # Room, жизненный цикл
│   │   ├── id.rs             # RoomSecret, HKDF-производные
│   │   ├── crypto.rs         # XChaCha20 seal/open, подписи событий
│   │   ├── event.rs          # RoomEvent, lamport
│   │   ├── rendezvous.rs     # pkarr publish/resolve
│   │   └── sync.rs           # qbl/room-sync/1
│   ├── store.rs              # redb-таблицы
│   ├── settings.rs
│   └── events.rs             # CoreEvent → UI
└── tests/                    # transfer.rs, resume.rs, swarm.rs, room.rs
src-tauri/
├── src/{main.rs, commands.rs, tray.rs, dto.rs}
├── tauri.conf.json           # NSIS currentUser, fileAssociations .qbl, deep-link qbl
└── icons/
ui/                           # Svelte 5 + Vite
├── src/
│   ├── styles/tokens.css     # дизайн-токены (light/dark)
│   ├── lib/ui/               # Button, Card, Progress, Input, Toggle, Badge, Dialog, Toast
│   ├── lib/api.ts            # типизированные invoke/listen по contracts/ipc.md
│   ├── lib/stores/           # transfers, rooms, settings
│   └── routes/               # Transfers, ShareDetail, Rooms, RoomView, Settings, Onboarding
└── package.json
```

**Structure Decision**: Cargo workspace с `crates/qbl-core` (вся логика сети/хранения, тестируется без UI) и `src-tauri` (тонкий слой IPC/трей/ОС-интеграции); web-UI в `ui/`.

## Phasing (для tasks)

0. **Spike**: совместимый набор версий iroh/blobs/gossip; TryReference import/export на файле 20 ГБ; throttling API provider events.
1. **Setup**: workspace, Tauri+Svelte scaffold, токены и UI-примитивы.
2. **Foundation**: identity, net, store, settings, events, IPC-каркас.
3. **US1 (MVP)**: share → invite → download → докачка → проверка → export; экраны «Передачи», «Поделиться», «Открыть приглашение»; ассоциация .qbl.
4. **US2**: swarm, лимиты соединений/очередь/idle, экран участников.
5. **US3**: комнаты (id, crypto, events, gossip, rendezvous, sync), экраны комнат и чата.
6. **US4**: лимиты скорости, автозапуск, трей, уведомления, свой relay, тема/язык, настройки.
7. **Polish**: NSIS-сборка, иконки, edge cases, quickstart-прогон.

## Complexity Tracking

| Решение | Зачем | Почему не проще |
|---|---|---|
| pkarr-rendezvous для комнат | вход по одному короткому ID без создателя онлайн | ID с адресом создателя ломает FR-018; свой сервер — централизация |
| Свой append-only лог вместо iroh-docs | простой чат + догон | iroh-docs — CRDT KV, избыточен и тяжелее |
