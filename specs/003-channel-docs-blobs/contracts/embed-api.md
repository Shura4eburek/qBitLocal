# Contract: embed API `qbl_core::channel` (дополнения 003)

Дополняет [002 embed-api](../../002-update-channel/contracts/embed-api.md). Существующие методы не меняются.

```rust
pub use iroh_blobs::Hash; // BLAKE3

impl Channel {
    /// Текущий документ вида `kind` (содержимое скачано и сверено) или None.
    pub fn document(&self, kind: &str) -> Option<Vec<u8>>;
    /// Seq текущего документа (для UI/логов).
    pub fn document_seq(&self, kind: &str) -> Option<u64>;

    /// Файл по хешу: зеркала → пиры → fallback_urls; dest — путь файла.
    pub async fn fetch_blob(
        &self,
        hash: Hash,
        size: u64,
        dest: &Path,
        progress: impl Fn(BlobProgress) + Send + Sync + 'static,
        fallback_urls: &[String],
    ) -> ChannelResult<PathBuf>;
    /// Отменяет fetch_blob этого хеша: Err(Cancelled), временных файлов нет.
    pub fn cancel_blob(&self, hash: Hash);

    /// Раздаёт файлы из dir (рекурсивно), чей BLAKE3 входит в hashes; заменяет прежний набор этого dir.
    pub async fn provide(&self, hashes: &[Hash], dir: &Path) -> ChannelResult<ProvideReport>;
    /// Раздаёт все файлы dir (режим зеркала сида).
    pub async fn provide_all(&self, dir: &Path) -> ChannelResult<ProvideReport>;
    /// Снимает раздачу dir.
    pub async fn unprovide(&self, dir: &Path);

    /// Издатель: публикует документ (см. formats.md); seq = None → следующий.
    pub async fn publish_doc(&self, key: &PublisherSecret, kind: &str, content: Vec<u8>, seq: Option<u64>)
        -> ChannelResult<DocOutcome>;
    /// Издатель: ждёт, пока другой узел объявит этот документ у себя.
    pub async fn wait_doc_replicated(&self, kind: &str, seq: u64, timeout: Option<Duration>)
        -> ChannelResult<EndpointId>;
}

pub struct ChannelOptions { /* поля 002 … */ pub mirror: bool /* по умолчанию false; seed(): false */ }

pub struct BlobProgress { pub hash: Hash, pub downloaded: u64, pub total: u64, pub bytes_per_sec: u64, pub source: BlobSource }
pub enum BlobSource { Local, Mirror(EndpointId), Peer(EndpointId), Url(String) }
pub struct ProvideReport { pub files: u32, pub bytes: u64, pub skipped: u32 }
pub struct DocOutcome { pub kind: String, pub seq: u64, pub size: u64, pub blake3: Hash }

#[non_exhaustive]
pub enum ChannelEvent {
    NewVersion(Manifest), Sources { count: u32 }, ReleaseState { .. }, // 002
    /// Новый текущий документ вида `kind` (после сверки содержимого).
    Document { kind: String },
}

pub enum ChannelError { /* варианты 002 …, переиспользуются: NoSources, HashMismatch, DiskFull, Cancelled, Io */
    /// Документ больше 4 МиБ.
    DocTooLarge { size: u64 },
    /// seq не больше последнего (или равен при другом содержимом).
    SeqNotGreater { kind: String, seq: u64, latest: u64 },
    /// kind вне 1..=32 [a-z0-9._-].
    InvalidKind,
}
```

Поведение:
- `fetch_blob`: если `dest` уже совпадает — `Ok` без сети. Место проверяется до старта (`size` + 10 %). Файл появляется атомарно (`dest.qbl-part` → `rename`). Ошибки различимы (spec FR-011). Конкурентные вызовы с одним хешем объединяются.
- `fallback_urls`: `https://`/`http://`; ответ длиннее `size` обрывается; см. research R6.
- `provide`: хеширует файлы в фоне (кэш `(path,size,mtime)`), объявляет готовые по мере хеширования; `ProvideReport.skipped` — файлы, чей хеш не в `hashes`.
- Совместимость исходников: новый вариант `ChannelEvent` и `#[non_exhaustive]` ломают исчерпывающий `match` у потребителя (один раз); новое поле `ChannelOptions.mirror` ломает литерал структуры — использовать `ChannelOptions::new/seed`.
