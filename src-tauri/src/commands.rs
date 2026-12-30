//! Tauri commands of contracts/ipc.md (US1 + identity/settings/network).

use std::io::Read;
use std::path::{Path, PathBuf};

use qbl_core::events::{ConnType, OnlinePeer, PeerInfo};
use qbl_core::friend::{FriendAdd, FriendCodeInfo, FriendInfo, FriendRedeemInfo};
use qbl_core::room::{RoomFile, RoomInfo};
use serde_json::Value;
use qbl_core::invite::InviteV1;
use qbl_core::invite_file::MAX_FILE_BYTES;
use qbl_core::store::{DownloadRecord, DownloadState};
use qbl_core::{CoreError, IdentityInfo, NetStatus, Node, Settings, id_to_hex};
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
pub async fn settings_set(
    app: AppHandle,
    state: State<'_, AppState>,
    settings: Settings,
) -> CmdResult<Settings> {
    let saved = state.node.set_settings(settings).await?;
    apply_autostart(&app, saved.autostart);
    crate::tray::refresh(&app);
    Ok(saved)
}

/// Registers/unregisters the start at login (with `--minimized`).
fn apply_autostart(app: &AppHandle, enabled: bool) {
    use tauri_plugin_autostart::ManagerExt;
    let launcher = app.autolaunch();
    if launcher.is_enabled().unwrap_or(false) == enabled {
        return;
    }
    let res = if enabled { launcher.enable() } else { launcher.disable() };
    if let Err(e) = res {
        tracing::warn!("autostart: {e}");
    }
}

#[tauri::command]
pub fn app_restart_required(state: State<'_, AppState>) -> bool {
    state.node.restart_required()
}

#[tauri::command]
pub fn app_restart(app: AppHandle) {
    app.restart();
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
pub fn share_cancel_create(state: State<'_, AppState>, path: PathBuf) -> bool {
    state.node.cancel_share_create(path)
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

/// Whole contents of a `.qbl` file: a regular UTF-8 file of at most [`MAX_FILE_BYTES`].
pub(crate) fn read_invite_file(path: &Path) -> qbl_core::Result<String> {
    let invalid = |msg: &str| CoreError::InvalidInvite(msg.into());
    if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("qbl")) {
        return Err(invalid("not a .qbl file"));
    }
    let meta = std::fs::metadata(path)?;
    if !meta.is_file() {
        return Err(invalid("not a file"));
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err(invalid("the file is too large"));
    }
    // The file may grow after the check: never read past the limit.
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(invalid("the file is too large"));
    }
    String::from_utf8(bytes).map_err(|_| invalid("the file is not UTF-8 text"))
}

#[tauri::command]
pub async fn invite_read_file(path: PathBuf) -> CmdResult<InviteTextDto> {
    let text = tauri::async_runtime::spawn_blocking(move || read_invite_file(&path))
        .await
        .map_err(AppError::internal)??;
    Ok(InviteTextDto { text })
}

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

// --- Rooms ---------------------------------------------------------------------------

#[tauri::command]
pub async fn room_create(
    state: State<'_, AppState>,
    name: String,
    member_limit: Option<u8>,
) -> CmdResult<RoomInfo> {
    Ok(state.node.room_create(&name, member_limit).await?)
}

#[tauri::command]
pub async fn room_join(state: State<'_, AppState>, id_text: String) -> CmdResult<RoomInfo> {
    Ok(state.node.room_join(&id_text).await?)
}

#[tauri::command]
pub fn room_list(state: State<'_, AppState>) -> CmdResult<Vec<RoomInfo>> {
    Ok(state.node.room_list()?)
}

#[tauri::command]
pub async fn room_leave(state: State<'_, AppState>, id: String) -> CmdResult<()> {
    Ok(state.node.room_leave(&id).await?)
}

#[tauri::command]
pub fn room_messages(
    state: State<'_, AppState>,
    id: String,
    before: Option<String>,
    limit: usize,
) -> CmdResult<Vec<Value>> {
    Ok(state.node.room_messages(&id, before.as_deref(), limit)?)
}

#[tauri::command]
pub async fn room_send(state: State<'_, AppState>, id: String, text: String) -> CmdResult<Value> {
    Ok(state.node.room_send(&id, &text).await?)
}

#[tauri::command]
pub async fn room_share_file(
    state: State<'_, AppState>,
    id: String,
    path: PathBuf,
) -> CmdResult<Value> {
    Ok(state.node.room_share_file(&id, path).await?)
}

#[tauri::command]
pub async fn room_download_file(
    state: State<'_, AppState>,
    id: String,
    root_hash: String,
    target_dir: Option<PathBuf>,
) -> CmdResult<DownloadDto> {
    let rec = state.node.room_download_file(&id, &root_hash, target_dir).await?;
    Ok(download_dto(&state.node, rec).await)
}

#[tauri::command]
pub async fn room_remove_file(
    state: State<'_, AppState>,
    id: String,
    root_hash: String,
) -> CmdResult<Value> {
    Ok(state.node.room_remove_file(&id, &root_hash).await?)
}

#[tauri::command]
pub async fn room_files(state: State<'_, AppState>, id: String) -> CmdResult<Vec<RoomFile>> {
    Ok(state.node.room_files(&id).await?)
}

#[tauri::command]
pub fn room_presence(state: State<'_, AppState>, id: String) -> CmdResult<Vec<OnlinePeer>> {
    Ok(state.node.room_presence(&id)?)
}

#[tauri::command]
pub fn room_mark_read(state: State<'_, AppState>, id: String) -> CmdResult<()> {
    Ok(state.node.room_mark_read(&id)?)
}

// --- Friends (specs/004-friends-direct-messages/contracts/ipc.md) ----------------------

#[tauri::command]
pub fn friend_code_create(state: State<'_, AppState>) -> CmdResult<FriendCodeInfo> {
    Ok(state.node.friend_code_create()?)
}

#[tauri::command]
pub fn friend_code_list(state: State<'_, AppState>) -> CmdResult<Vec<FriendCodeInfo>> {
    Ok(state.node.friend_code_list()?)
}

#[tauri::command]
pub fn friend_code_revoke(state: State<'_, AppState>, token: String) -> CmdResult<()> {
    Ok(state.node.friend_code_revoke(&token)?)
}

#[tauri::command]
pub async fn friend_add(state: State<'_, AppState>, code: String) -> CmdResult<FriendAdd> {
    Ok(state.node.friend_add(&code).await?)
}

#[tauri::command]
pub fn friend_pending(state: State<'_, AppState>) -> CmdResult<Vec<FriendRedeemInfo>> {
    Ok(state.node.friend_pending()?)
}

#[tauri::command]
pub fn friend_pending_cancel(state: State<'_, AppState>, creator: String) -> CmdResult<()> {
    Ok(state.node.friend_pending_cancel(&creator)?)
}

#[tauri::command]
pub fn friend_list(state: State<'_, AppState>) -> CmdResult<Vec<FriendInfo>> {
    Ok(state.node.friend_list()?)
}

#[tauri::command]
pub fn friend_rename(
    state: State<'_, AppState>,
    endpoint_id: String,
    alias: Option<String>,
) -> CmdResult<FriendInfo> {
    Ok(state.node.friend_rename(&endpoint_id, alias.as_deref())?)
}

#[tauri::command]
pub async fn friend_remove(state: State<'_, AppState>, endpoint_id: String) -> CmdResult<()> {
    Ok(state.node.friend_remove(&endpoint_id).await?)
}

/// A newer release on GitHub (`latest.json` of the latest release, signed by the updater key).
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub version: String,
    pub notes: Option<String>,
}

async fn find_update(app: &AppHandle) -> CmdResult<Option<tauri_plugin_updater::Update>> {
    use tauri_plugin_updater::UpdaterExt;
    let updater = app.updater().map_err(AppError::internal)?;
    updater.check().await.map_err(AppError::internal)
}

/// Checks the latest GitHub release; `None` when this version is current.
#[tauri::command]
pub async fn update_check(app: AppHandle) -> CmdResult<Option<UpdateInfo>> {
    Ok(find_update(&app).await?.map(|u| UpdateInfo { version: u.version.clone(), notes: u.body.clone() }))
}

/// Downloads the signed installer (progress in `update://progress` as `[done, total]`),
/// runs it and restarts. On Windows the installer closes the app itself.
#[tauri::command]
pub async fn update_install(app: AppHandle) -> CmdResult<()> {
    use tauri::Emitter;
    let Some(update) = find_update(&app).await? else { return Ok(()) };
    let mut done: u64 = 0;
    let progress = app.clone();
    update
        .download_and_install(
            move |chunk, total| {
                done += chunk as u64;
                let _ = progress.emit("update://progress", (done, total));
            },
            || {},
        )
        .await
        .map_err(AppError::internal)?;
    app.restart();
}
