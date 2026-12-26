# Contract: встраиваемое API `qbl_core::channel`

Асинхронное (tokio). Все типы `Send + Sync`. Это контракт поведения, а не окончательный код.

```rust
pub struct ChannelOptions {
    pub data_dir: PathBuf,          // кэш, state.redb, identity узла
    pub relay: RelayChoice,         // Default | Custom(url)
    pub keep: u8,                   // версий в кэше, по умолчанию 1 (сид — 3)
    pub seed: bool,                 // раздавать скачанное, по умолчанию true (FR-020)
    pub auto_download: bool,        // сразу качать каждую новую версию в кэш (сид)
    pub source_timeout: Duration,   // ожидание источника в download(), по умолчанию 120 с
    pub role: ChannelRole,          // Client | Seed | Publisher (хранится в состоянии канала)
    pub bootstrap: Vec<EndpointId>, // известные участники помимо rendezvous (R10)
}
// ChannelOptions::new(data_dir) — клиент; ChannelOptions::seed(data_dir) — keep 3, auto_download.

impl Channel {
    pub async fn open(id: &str, publisher_pubkey: &str, opts: ChannelOptions) -> Result<Channel, ChannelError>;
    pub async fn open_on(node: &Node, id: &str, publisher_pubkey: &str, opts: ChannelOptions) -> Result<Channel, ChannelError>; // data_dir/relay игнорируются

    /// Последняя валидная версия из локального состояния; не блокирует.
    pub fn latest(&self) -> Option<Manifest>;
    /// Догоняет канал у онлайн-участников (до `timeout`), затем возвращает latest().
    /// Err(NoSources), если за timeout не ответил ни один участник — даже когда локально
    /// версия есть (её даёт latest()); так «нет источников» не путается с «обновлений нет».
    pub async fn refresh(&self, timeout: Duration) -> Result<Option<Manifest>, ChannelError>;

    pub fn subscribe(&self) -> broadcast::Receiver<ChannelEvent>;
    pub fn sources(&self) -> u32;
    pub fn online(&self) -> Vec<EndpointId>;
    pub fn versions(&self) -> Vec<Manifest>;      // известные версии, новые первыми

    /// Скачивает в кэш, затем атомарно кладёт копию в `dest` (файл).
    /// Возвращает `dest` после сверки BLAKE3. Повторный вызов докачивает.
    pub async fn download(
        &self,
        manifest: &Manifest,
        dest: &Path,
        progress: impl Fn(DownloadProgress) + Send + Sync + 'static,
    ) -> Result<PathBuf, ChannelError>;
    /// Прерывает download(); тот вернёт Err(Cancelled). Частичные данные остаются для докачки.
    pub fn cancel(&self, manifest: &Manifest);

    pub async fn close(self);   // Gone в рой, остановка своего Node (если open)
}

pub struct Manifest { pub id: [u8; 32], pub collection_root: [u8; 32], pub version: semver::Version, pub build_id: String, pub file_name: String,
                      pub size: u64, pub blake3: [u8; 32], pub notes: String, pub published_at: u64 }

pub enum ChannelEvent { NewVersion(Manifest), Sources { count: u32 }, ReleaseState { version: semver::Version, state: ReleaseState } }

pub enum ChannelError {
    InvalidChannelId, InvalidPublisherKey,
    NoSources,                       // никого онлайн за отведённое время
    BadSignature(&'static str),      // причина decode|format|signature|channel|limits; только из verify_manifest()
    HashMismatch,                    // файл в кэше/dest не совпал с manifest.blake3 (dest не тронут)
    DiskFull { needed: u64, available: u64 },
    Cancelled,
    VersionNotGreater { version: String, latest: String }, // publish(): версия не выше latest/last_published
    VersionConflict(String),         // publish(): та же версия с другим архивом
    InvalidManifest(String),         // publish(): версия не semver, поля вне пределов
    Io(std::io::Error),
    Network(String),
}

/// Офлайн-проверка: подпись + канал + пределы полей.
pub fn verify_manifest(signed: &[u8], channel_id: &str, publisher_pubkey: &str) -> Result<Manifest, ChannelError>;
```

## Поведение

- `Stopped` из роя 001 для раздач канала игнорируется. Онлайн-участники канала постоянно добавляются в рой каждой активной версии (research R3).
- `open` не ждёт сеть: возвращается сразу, догон и подписка идут в фоне. Если сеть недоступна, внешнее приложение всё равно запускается.
- `NewVersion` приходит один раз на версию выше `highest`, в том числе после догона при `open`.
- `download` с `sources == 0` ждёт источники до 120 с (`ChannelOptions` может переопределить), затем `NoSources`. Пока идёт ожидание, прогресс сообщает `sources: 0`.
- `DiskFull` проверяется до начала скачивания по остатку: на томе кэша нужно `size − уже скачано`, на томе `dest` — `size` на копию. Если это один том, требования складываются (≈ 2 × size).
- Файл в `dest` заменяется только через `dest.qbl-part` + rename. Если сверка не прошла, `dest` не меняется, а `.qbl-part` удаляется.
- Раздача скачанного идёт, пока `Channel` открыт. После `close` кэш остаётся, и при следующем `open` раздача возобновляется без перекачки.
- Лицензия: `qbl-core` — MIT. Встраивание в GPL-3.0 допустимо.
