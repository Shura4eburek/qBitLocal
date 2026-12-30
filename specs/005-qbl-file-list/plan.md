# Implementation Plan: Файл .qbl со списком файлов раздачи

**Branch**: `005-qbl-file-list` | **Date**: 2026-12-30 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `/specs/005-qbl-file-list/spec.md`

## Summary

В `.qbl` второй строкой добавляется сжатый список файлов: служебные блобы раздачи и размеры. Имена и хеши доказываются хешем из приглашения. Окно строит дерево без сети, а загрузка кладёт эти блобы в своё хранилище и пропускает этап метаданных. Кнопка «Сохранить .qbl» появляется в списке передач и на странице раздачи. Без списка раздачу можно скачать целиком (сделано).

## Technical Context

**Language/Version**: Rust (edition workspace), TypeScript, Svelte 5

**Primary Dependencies**: iroh-blobs 0.105, postcard, data-encoding, `flate2` (уже в Cargo.lock, становится прямой зависимостью), Tauri 2

**Storage**: файлы в `data_dir/download-lists/`; схема redb не меняется

**Testing**: cargo test (интеграционные на localhost), vitest, svelte-check

**Target Platform**: Windows 10/11

**Project Type**: desktop-app

**Performance Goals**: 104 000 файлов: дерево ≤ 3 с, сохранение ≤ 5 с, `.qbl` ≤ 10 МБ

**Constraints**: старые ссылки и `.qbl` открываются; сетевой протокол не меняется; открытие `.qbl` не требует сети

**Scale/Scope**: до 2 000 000 файлов в списке; 3 экрана UI, 1 новая команда

## Constitution Check

Конституция проекта не заполнена (шаблон), проверяемых ограничений нет. После проектирования — без изменений.

## Project Structure

### Documentation (this feature)

```text
specs/005-qbl-file-list/
├── plan.md
├── research.md
├── data-model.md
├── quickstart.md
├── contracts/formats.md
└── tasks.md             # создаёт /speckit-tasks
```

### Source Code (repository root)

```text
crates/qbl-core/src/
├── invite_file.rs       # новый: разбор и запись .qbl, FileListV1, проверки, пределы
├── download.rs          # inspect/start со списком, загрузка списка в хранилище, сверка размеров
└── share.rs             # save_invite пишет список
crates/qbl-core/tests/
├── invite_list.rs       # новый: офлайн-просмотр, выбор, порча, перезапуск
└── many_files.rs        # замеры на 104 000
src-tauri/src/
├── main.rs              # argv: содержимое .qbl целиком
├── commands.rs, dto.rs  # invite_read_file, list_rejected
ui/src/
├── routes/OpenInviteDialog.svelte   # содержимое файла отдельно от поля ввода
├── routes/Transfers.svelte          # кнопка, исправление перетаскивания
├── routes/ShareDetail.svelte        # кнопка
└── lib/ (api.ts, mockApi.ts), locales/
README.md
```

**Structure Decision**: существующая структура; новый модуль `invite_file.rs`, чтобы не раздувать `invite.rs` и `download.rs`.

## Порядок работ

1. US1: готова в рабочем дереве, остаётся прогон тестов.
2. Ядро: формат, проверки, `save_invite`.
3. Ядро: просмотр и загрузка со списком, сверка размеров.
4. Tauri и UI: все способы открытия, кнопки.
5. Замеры на 104 000, README, `/code-review` один раз в конце.

## Риски

- Полная загрузка 104 000 файлов ещё не подтверждена (тест идёт). Если она не укладывается по времени или падает, исправление добавляется в задачи.
- Просмотр и старт передают через IPC до ~6 МБ текста; если это замедлит окно, содержимое останется в ядре, а UI получит короткий ключ.
