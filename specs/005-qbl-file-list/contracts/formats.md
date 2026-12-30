# Contracts: `.qbl` и IPC

## Файл `<name>.qbl`
```text
qbl1<base32 приглашения>\n
qbl-list1:<base64 (стандартный, с паддингом) от deflate(postcard(FileListV1))>\n
```
- Кодировка UTF-8; BOM, CRLF и пустые строки допустимы. Второй строки может не быть (прежний формат).
- Неизвестная вторая строка игнорируется; `qbl-list1:` с ошибкой → список отброшен, приглашение действует.
- Ошибка первой строки → `InvalidInvite`.
- Пределы: файл 64 МБ, распакованный список 256 МБ, 2 000 000 файлов.
- Ссылка `qbl://invite/<text>` не меняется и список не содержит.

## IPC
| Команда | Вход | Выход | Изменение |
|---|---|---|---|
| `invite_inspect` | `{ text }` | `InvitePreviewDto { root_hash, name, size, file_count, files, files_known, list_rejected }` | `text` — ссылка или содержимое `.qbl`; со списком сеть не используется |
| `download_start` | `{ text, target_dir?, selected? }` | `DownloadDto` | `text` — то же |
| `share_save_invite` | `{ id, path }` | — | пишет `.qbl` со списком, атомарно |
| `invite_read_file` | `{ path }` | `{ text }` | новая; только `.qbl`, ≤ 64 МБ |
| событие `app://open-invite` | `{ text }` | — | `text` — содержимое файла или ссылка |
