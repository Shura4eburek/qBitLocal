# Contract: CLI `qbl-publish` и `qbl-seed`

Общие флаги: `--data-dir PATH`, `--relay URL`, `--log-level info|debug`, `--json` (машиночитаемый вывод итогов).
Коды выхода: `0` успех, `1` ошибка использования, `2` сеть/источники, `3` проверка (подпись/хеш/версия), `4` диск.

## qbl-publish

| Команда | Поведение |
|---|---|
| `keygen [--out publisher.key] [--force]` | Создаёт ключ и печатает `qblpk1…`. Если файл есть, без `--force` выходит с кодом 1; с `--force` переименовывает старый в `.bak-<ts>`. |
| `pubkey [--key …]` | Печатает публичный ключ существующего файла. |
| `channel new --key …` | Создаёт ID канала, печатает `channel: <ID>` и `publisher: qblpk1…` (вставить в клиент и `seed.toml`). |
| `publish <archive> --channel ID --version X [--notes TEXT\|--notes-file F] [--build-id S] [--key …] [--wait-timeout DUR] [--linger]` | Догоняет канал (до 30 с), отказывает с кодом 3, если `X <= latest` или `<= last_published`. Затем создаёт раздачу, подписывает и публикует манифест и раздаёт архив до первой полной копии на другом узле (`--linger` — дольше). Печатает прогресс отдачи и строку `replicated: <endpoint>`. Если та же версия уже опубликована с тем же `blake3`, продолжает раздачу без нового манифеста; если с другим `blake3`, выходит с кодом 3. |
| `status --channel ID` | Печатает онлайн-участников, `latest` и для каждой версии, у скольких участников она полная. |

## qbl-seed

| Команда | Поведение |
|---|---|
| `run [--config seed.toml] [--channel ID --publisher PK] [--keep 3] [--log-file F]` | Работает как демон, см. research R7. Флаги перекрывают `seed.toml`. |
| `status [--config …]` | Подключается к локальному запущенному сиду (файл состояния `<data>/seed-status.json`, обновляется каждые 30 с) и печатает версии, пиров и время последней активности. |

`seed.toml`:
```toml
channel = "<ID>"
publisher = "qblpk1…"
keep = 3
data_dir = "~/.local/share/qbl-seed"   # по умолчанию
relay = ""                              # пусто = n0
log_file = "~/.local/share/qbl-seed/seed.log"
bootstrap = []                          # необязательно: endpoint ID других узлов, если pkarr-rendezvous недоступен (research R10)
```

Формат строк журнала (stderr/файл): `<rfc3339> <LEVEL> <message> key=value…`. Обязательные события: `release.new`, `release.verified`, `release.pruned`, `release.rejected reason=…`, `peers count=…`, `disk.low needed=… available=…`.
