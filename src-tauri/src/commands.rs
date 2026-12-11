//! Tauri commands of contracts/ipc.md (US1 + identity/settings/network).

use std::path::PathBuf;

use qbl_core::events::{ConnType, PeerInfo};
use qbl_core::invite::InviteV1;
use qbl_core::store::{DownloadRecord, DownloadState};
use qbl_core::{IdentityInfo, NetStatus, Node, Settings, id_to_hex};
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

use crate::AppState;
use crate::dto::*;

async fn download_dto(node: &Node, rec: DownloadRecord) -> DownloadDto {
    let conn = if matches!(rec.state, DownloadState::Downloading | DownloadState::Connecting) {
        node.peers_of(&id_to_hex(&rec.id))
            .await
            .ok()
            .and_then(|peers| peers.into_iter().map(|p| p.conn_type).find(|c| *c != ConnType::None))
            .unwrap_or(ConnType::None)
    } else {
        ConnType::None
    };
    let queue_pos = node.download_queue_pos(&rec.id);
    DownloadDto::new(rec, conn, queue_pos)
}

// --- Identity, settings, network -----------------------------------------------------

#[tauri::command]
pub fn identity_get(state: State<'_, AppState>) -> IdentityInfo {
    state.node.identity()
}

#[tauri::command]
pub async fn identity_set_nickname(
    state: State<'_, AppState>,
    nickname: String,
) -> CmdResult<IdentityInfo> {
    Ok(state.node.set_nickname(&nickname).await?)
}

#[tauri::command]
pub fn settings_get(state: State<'_, AppState>) -> Settings {
    state.node.settings()
}

#[tauri::command]
pub async fn settings_set(state: State<'_, AppState>, settings: Settings) -> CmdResult<Settings> {
    Ok(state.node.set_settings(settings).await?)
}

#[tauri::command]
pub fn net_status(state: State<'_, AppState>) -> NetStatus {
    state.node.net_status()
}

/// Invite from the command line of the first launch; returned once.
#[tauri::command]
pub fn app_pending_invite(state: State<'_, AppState>) -> Option<String> {
    state.pending_invite.lock().ok().and_then(|mut p| p.take())
}

// --- Shares ---------------------------------------------------------------------------

#[tauri::command]
pub async fn share_create(state: State<'_, AppState>, path: PathBuf) -> CmdResult<ShareDto> {
    Ok(state.node.create_share(path).await?.into())
}

#[tauri::command]
pub async fn share_list(state: State<'_, AppState>) -> CmdResult<Vec<ShareDto>> {
    Ok(state.node.list_shares().await?.into_iter().map(Into::into).collect())
}

#[tauri::command]
pub async fn share_pause(state: State<'_, AppState>, id: String) -> CmdResult<()> {
    Ok(state.node.pause_share(&id).await?)
}

#[tauri::command]
pub async fn share_resume(state: State<'_, AppState>, id: String) -> CmdResult<()> {
    Ok(state.node.resume_share(&id).await?)
}

#[tauri::command]
pub async fn share_stop(state: State<'_, AppState>, id: String) -> CmdResult<()> {
    Ok(state.node.stop_share(&id).await?)
}

#[tauri::command]
pub async fn share_invite(state: State<'_, AppState>, id: String) -> CmdResult<InviteTextDto> {
    Ok(InviteTextDto {
        text: state.node.share_invite_text(&id).await?,
    })
}

#[tauri::command]
pub async fn share_save_invite(
    state: State<'_, AppState>,
    id: String,
    path: PathBuf,
) -> CmdResult<()> {
    Ok(state.node.save_invite(&id, path).await?)
}

// --- Invites & downloads --------------------------------------------------------------

#[tauri::command]
pub async fn invite_inspect(state: State<'_, AppState>, text: String) -> CmdResult<InvitePreviewDto> {
    Ok(state.node.inspect_invite(&text).await?.into())
}

#[tauri::command]
pub async fn download_start(
    state: State<'_, AppState>,
    text: String,
    target_dir: Option<PathBuf>,
    selected: Option<Vec<u32>>,
) -> CmdResult<DownloadDto> {
    let rec = state.node.start_download(&text, target_dir, selected).await?;
    Ok(download_dto(&state.node, rec).await)
}

#[tauri::command]
pub async fn download_list(state: State<'_, AppState>) -> CmdResult<Vec<DownloadDto>> {
    let list = state.node.list_downloads().await?;
    let mut out = Vec::with_capacity(list.len());
    for rec in list {
        out.push(download_dto(&state.node, rec).await);
    }
    Ok(out)
}

#[tauri::command]
pub async fn download_pause(state: State<'_, AppState>, id: String) -> CmdResult<()> {
    Ok(state.node.pause_download(&id).await?)
}

#[tauri::command]
pub async fn download_resume(state: State<'_, AppState>, id: String) -> CmdResult<()> {
    Ok(state.node.resume_download(&id).await?)
}

#[tauri::command]
pub async fn download_remove(
    state: State<'_, AppState>,
    id: String,
    delete_files: Option<bool>,
) -> CmdResult<()> {
    Ok(state.node.remove_download(&id, delete_files.unwrap_or(false)).await?)
}

#[tauri::command]
pub async fn download_open_folder(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> CmdResult<()> {
    let dir = state.node.download_location(&id).await?;
    // A folder share is exported into `<target>/<name>`; open it when it exists.
    let named = state
        .node
        .list_downloads()
        .await?
        .into_iter()
        .find(|r| id_to_hex(&r.id) == id)
        .and_then(|r| InviteV1::decode(&r.invite).ok())
        .map(|i| dir.join(&i.name))
        .filter(|p| p.is_dir());
    let path = named.unwrap_or(dir);
    app.opener()
        .open_path(path.display().to_string(), None::<&str>)
        .map_err(AppError::internal)
}

#[tauri::command]
pub async fn peers_of(state: State<'_, AppState>, id: String) -> CmdResult<Vec<PeerInfo>> {
    Ok(state.node.peers_of(&id).await?)
}

#[tauri::command]
pub fn peers_watch(state: State<'_, AppState>, id: Option<String>) -> CmdResult<()> {
    Ok(state.node.watch_peers(id.as_deref())?)
}
