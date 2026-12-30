---
description: "Task list for 005-qbl-file-list"
---

# Tasks: Файл .qbl со списком файлов раздачи

**Input**: Design documents from `specs/005-qbl-file-list/`

**Prerequisites**: plan.md, spec.md, research.md (R1–R8), data-model.md, contracts/formats.md, quickstart.md

**Tests**: включены — план и quickstart требуют автотестов и замеров на 104 000 файлов.

**Organization**: US1 скачать без списка (P1), US2 открыть `.qbl` со списком (P1), US3 сохранить `.qbl` в любой момент (P2).

## Format: `[ID] [P?] [Story] Description`

- **[P]**: можно параллельно (разные файлы, нет зависимости от незавершённых задач)
- Неизменяемые ограничения:
  - `InviteV1`, текст ссылки и сетевые протоколы — байт в байт;
  - `DownloadRecord`, `ShareRecord` и схема redb не меняются;
  - вне проверенного списка ничего из `.qbl` не попадает в хранилище загрузки.

---

## Phase 1: Setup

- [X] T001 Добавить прямую зависимость `flate2` (версия из `Cargo.lock`, бэкенд на Rust) в `crates/qbl-core/Cargo.toml`; объявить модуль `invite_file` в `crates/qbl-core/src/lib.rs`

---

## Phase 2: Foundational (блокирует US2 и US3)

- [X] T002 Создать `crates/qbl-core/src/invite_file.rs`: `FileListV1 { hash_seq, meta, sizes }`, запись и разбор файла по contracts/formats.md. Правила из data-model.md: «длина кратна 32; `blake3 == InviteV1.root_hash`; элементов = файлов + 1»; «`blake3 == hash_seq[0]`»; «сумма без переполнения = `InviteV1.total_size`»; «Число файлов = `InviteV1.file_count`, не больше 2 000 000». Пределы: файл 64 МБ, распаковка 256 МБ через чтение с пределом
- [X] T003 Unit-тесты в `crates/qbl-core/src/invite_file.rs`: запись и чтение; старый однострочный файл; BOM, CRLF и пустые строки; неизвестная вторая строка; порча каждого поля; неверная сумма размеров; превышение пределов («бомба»); первая непустая строка нового файла разбирается прежним `InviteV1::from_file_contents`

**Checkpoint**: формат читается, пишется и отвергает неверные данные.

---

## Phase 3: User Story 1 - Скачать раздачу, когда список не пришёл (Priority: P1) 🎯 MVP

**Goal**: верное число файлов и загрузка целиком без списка.

**Independent Test**: приглашение при выключенном отправителе показывает число файлов, «Скачать» активна.

- [X] T004 [US1] `file_count` из приглашения в `InvitePreview` (`crates/qbl-core/src/download.rs`) и `InvitePreviewDto` (`src-tauri/src/dto.rs`, `ui/src/lib/api.ts`)
- [X] T005 [US1] Пояснение и загрузка целиком без списка в `ui/src/routes/OpenInviteDialog.svelte`, тексты в `ui/src/locales/ru.json` и `ui/src/locales/en.json`
- [X] T006 [US1] Мок `mock:nolist` в `ui/src/lib/mockApi.ts` и тест в `ui/src/lib/fileTree.test.ts`
- [X] T007 [US1] Прогнать `inspect_without_sender_keeps_file_count` (`crates/qbl-core/tests/transfer.rs`) и загрузку 104 000 файлов по ссылке (`crates/qbl-core/tests/many_files.rs`); если загрузка не завершается, найти причину и исправить в `crates/qbl-core/src/download.rs`

**Checkpoint**: по ссылке раздача на 104 000 файлов скачивается полностью.

---

## Phase 4: User Story 2 - Открыть .qbl со списком файлов (Priority: P1)

**Goal**: дерево и выбор без сети, загрузка без этапа метаданных.

**Independent Test**: `.qbl` открыт при выключенном отправителе, выбраны файлы, после его запуска скачаны только они.

- [X] T008 [US2] `save_invite` пишет `.qbl` со списком в `crates/qbl-core/src/share.rs`: HashSeq и метаданные из хранилища, размеры из манифеста со сверкой порядка имён, запись через `write_atomic`. Нет манифеста или имена не совпали — размеры из хранилища
- [X] T009 [US2] Тесты в `crates/qbl-core/tests/invite_list.rs` до реализации T010–T012: просмотр при выключенном отправителе; выбор части файлов; повторное открытие даёт ту же загрузку; перезапуск получателя до появления отправителя; испорченный список → `list_rejected`, загрузка целиком работает; неверные размеры при верной сумме → верные файлы и верный `total_bytes`
- [X] T010 [US2] `inspect_invite` в `crates/qbl-core/src/download.rs`: `text` — ссылка или содержимое файла; со списком сеть не используется; поле `list_rejected`
- [X] T011 [US2] `start_download` в `crates/qbl-core/src/download.rs`: нужное место считается по списку, список сохраняется в `data_dir/download-lists/<id>` до записи загрузки; удаление после `Completed` и в `remove_download`
- [X] T012 [US2] `drive()`/`transfer()` в `crates/qbl-core/src/download.rs`: положить блобы списка и размеры в хранилище загрузки, если метаданных ещё нет; после загрузки содержимого заменить размеры настоящими и пересчитать `total_bytes`
- [X] T013 [P] [US2] Tauri: `invite_from_args` передаёт содержимое файла целиком (`src-tauri/src/main.rs`); команда `invite_read_file { path }` — «только `.qbl`, ≤ 64 МБ» (`src-tauri/src/commands.rs`); `list_rejected` в `src-tauri/src/dto.rs`
- [X] T014 [US2] `ui/src/lib/api.ts` и `ui/src/lib/mockApi.ts`: `inviteReadFile`, `list_rejected`, мок файла со списком
- [X] T015 [US2] `ui/src/routes/OpenInviteDialog.svelte`: содержимое файла хранится отдельно, в поле видна первая строка, правка поля сбрасывает файл; сообщение об отброшенном списке; тексты ru/en
- [X] T016 [US2] `ui/src/routes/Transfers.svelte`: перетаскивание `.qbl` читает содержимое через `inviteReadFile`, а не передаёт путь

**Checkpoint**: все три способа открытия дают одинаковое дерево без сети.

---

## Phase 5: User Story 3 - Сохранить .qbl в любой момент (Priority: P2)

**Goal**: кнопка в списке передач и на странице раздачи.

**Independent Test**: у раздачи прежней версии сохранить `.qbl` из обоих мест и открыть у получателя.

- [X] T017 [US3] Общая функция сохранения `.qbl` (выбор места, вызов, уведомление) в `ui/src/lib/` и её использование в `ui/src/routes/ShareDialog.svelte`
- [X] T018 [US3] Кнопка «Сохранить .qbl» для раздач в `ui/src/routes/Transfers.svelte`; скрыта, если раздача остановлена или готовится
- [X] T019 [P] [US3] Такая же кнопка в `ui/src/routes/ShareDetail.svelte`
- [X] T020 [US3] Тест в `crates/qbl-core/tests/invite_list.rs`: раздача после перезапуска узла сохраняется без повторной обработки файлов; остановленная — ошибка, файл не создаётся

---

## Phase 6: Polish

- [X] T021 Замеры на 104 000 в `crates/qbl-core/tests/many_files.rs`: `.qbl` ≤ 10 МБ (SC-002), сохранение ≤ 5 с (SC-004), открытие ≤ 3 с (SC-001), загрузка по `.qbl` (SC-003)
- [X] T022 [P] Замер дерева на 104 000 записей в `ui/src/lib/fileTree.test.ts`; при превышении бюджета SC-001 ускорить `ui/src/lib/fileTree.ts`
- [X] T023 [P] `README.md`: чем `.qbl` отличается от ссылки и где его сохранить (FR-015)
- [X] T024 Полный прогон: `cargo test`, `npm run check`, `npm test`, `cargo clippy`
- [X] T025 `/speckit-converge`, затем один раз `/code-review` на весь дифф и один раунд исправлений
- [ ] T026 Ручная проверка на двух профилях по quickstart.md, пункты 3–6

---

## Dependencies & Execution Order

- T001 → T002 → T003 → US2 и US3. US1 от них не зависит.
- US2: T008 → T009 → T010 → T011 → T012; T013 параллельно; T014 → T015 → T016.
- US3: T017 → T018, T019; T020 после T008.
- T021 после T012; T025 после T024.

## Parallel Example

- T013 вместе с T010–T012 (другие файлы).
- T022 и T023 вместе с T021.

## Implementation Strategy

1. **MVP**: US1 — получателю достаточно обновиться, чтобы скачать раздачу по имеющейся ссылке.
2. US2 и US3 вместе: список в `.qbl` полезен, только когда файл можно сохранить у готовой раздачи.
3. Релиз — отдельным решением пользователя.
