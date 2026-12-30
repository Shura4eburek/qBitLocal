//! DTOs of contracts/ipc.md. Share/Download DTOs are camelCase (as `ui/src/lib/api.ts`
//! expects), the rest keep the snake_case of the core types.

use qbl_core::download::{FileEntry, InvitePreview};
use qbl_core::events::ConnType;
use qbl_core::invite::InviteV1;
use qbl_core::store::{DownloadRecord, DownloadState, ShareRecord, ShareState};
use qbl_core::{CoreError, id_to_hex};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct AppError {
    pub code: String,
    pub message: String,
}

impl From<CoreError> for AppError {
    fn from(e: CoreError) -> Self {
        Self {
            code: e.code().to_string(),
            message: e.to_string(),
        }
    }
}

impl AppError {
    pub fn internal(message: impl std::fmt::Display) -> Self {
        Self {
            code: "Internal".into(),
            message: message.to_string(),
        }
    }
}

pub type CmdResult<T> = Result<T, AppError>;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShareDto {
    pub id: String,
    pub name: String,
    pub total_size: u64,
    pub file_count: u32,
    pub state: &'static str,
    pub created_at: u64,
    pub uploaded_bytes: u64,
    pub error: Option<String>,
}

impl From<ShareRecord> for ShareDto {
    fn from(r: ShareRecord) -> Self {
        let (state, error) = match r.state {
            ShareState::Preparing { .. } => ("Preparing", None),
            ShareState::Active => ("Active", None),
            ShareState::Paused => ("Paused", None),
            ShareState::Stopped => ("Stopped", None),
            ShareState::Error { reason } => ("Error", Some(reason)),
        };
        Self {
            id: id_to_hex(&r.id),
            name: r.name,
            total_size: r.total_size,
            file_count: r.file_count,
            state,
            created_at: r.created_at,
            uploaded_bytes: r.uploaded_bytes,
            error,
        }
    }
}

pub fn download_state(s: &DownloadState) -> (&'static str, Option<String>) {
    match s {
        DownloadState::Queued => ("Queued", None),
        DownloadState::Connecting => ("Connecting", None),
        DownloadState::Downloading => ("Downloading", None),
        DownloadState::Paused => ("Paused", None),
        DownloadState::WaitingForPeers => ("WaitingForPeers", None),
        DownloadState::Verifying => ("Verifying", None),
        DownloadState::Exporting => ("Exporting", None),
        DownloadState::Completed => ("Completed", None),
        DownloadState::Error { reason } => ("Error", Some(reason.clone())),
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadDto {
    pub id: String,
    pub name: String,
    pub total_bytes: u64,
    pub downloaded_bytes: u64,
    pub target_dir: String,
    pub state: &'static str,
    pub error: Option<String>,
    pub conn_type: ConnType,
    pub created_at: Option<u64>,
    pub queue_pos: Option<u32>,
}

impl DownloadDto {
    pub fn new(r: DownloadRecord, conn_type: ConnType, queue_pos: Option<u32>) -> Self {
        let invite = InviteV1::decode(&r.invite).ok();
        let (state, error) = download_state(&r.state);
        Self {
            id: id_to_hex(&r.id),
            name: invite
                .as_ref()
                .map_or_else(|| id_to_hex(&r.id), |i| i.name.clone()),
            total_bytes: r.total_bytes,
            downloaded_bytes: r.downloaded_bytes,
            target_dir: r.target_dir.display().to_string(),
            state,
            error,
            conn_type,
            created_at: invite.map(|i| i.created_at),
            queue_pos,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct InvitePreviewDto {
    pub root_hash: String,
    pub name: String,
    pub size: u64,
    pub file_count: u32,
    pub files: Vec<FileEntry>,
    pub files_known: bool,
    pub list_rejected: bool,
}

impl From<InvitePreview> for InvitePreviewDto {
    fn from(p: InvitePreview) -> Self {
        Self {
            root_hash: p.root_hash,
            name: p.name,
            size: p.size,
            file_count: p.file_count,
            files: p.files,
            files_known: p.files_known,
            list_rejected: p.list_rejected,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct InviteTextDto {
    pub text: String,
}
