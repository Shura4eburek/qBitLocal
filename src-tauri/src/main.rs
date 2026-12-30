#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod dto;
mod tray;

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use qbl_core::invite::InviteV1;
use qbl_core::{CoreEvent, Node, NodeConfig, id_to_hex};
use serde_json::json;
use tauri::{AppHandle, Emitter, Manager, RunEvent};
use tauri_plugin_autostart::MacosLauncher;
use tauri_plugin_notification::NotificationExt;
use tokio::sync::broadcast::error::RecvError;

pub struct AppState {
    pub node: Node,
    /// Invite from argv of the first launch, until the UI takes it.
    pub pending_invite: Mutex<Option<String>>,
}

/// `QBL_PROFILE` selects a separate data/config dir (two instances on one machine).
fn profile() -> Option<String> {
    std::env::var("QBL_PROFILE")
        .ok()
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'))
}

fn with_profile(dir: PathBuf, profile: Option<&str>) -> PathBuf {
    match profile {
        Some(p) => dir.join("profiles").join(p),
        None => dir,
    }
}

/// Finds an invite among command-line arguments: a `.qbl` file or a `qbl://` link.
fn invite_from_args<I, S>(args: I) -> Option<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    args.into_iter().skip(1).find_map(|arg| {
        let arg = arg.as_ref().trim();
        if arg.to_ascii_lowercase().starts_with("qbl://") {
            return InviteV1::decode(arg).ok().map(|i| i.encode());
        }
        // The whole file: the file list follows the invite line.
        let contents = commands::read_invite_file(Path::new(arg)).ok()?;
        InviteV1::from_file_contents(&contents).is_ok().then_some(contents)
    })
}

/// Asks WebView2 to trim its memory while the window is not in use (SC-006): it drops
/// caches when unfocused and grows back when focused again.
#[cfg(windows)]
fn webview_memory_low(app: &AppHandle, low: bool) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
        ICoreWebView2_19,
    };
    use windows_core::Interface;
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let _ = window.with_webview(move |wv| {
        let level = if low {
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
        } else {
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
        };
        // SAFETY: COM calls on the controller of a live webview, on its own thread.
        unsafe {
            if let Ok(core) = wv.controller().CoreWebView2()
                && let Ok(core19) = core.cast::<ICoreWebView2_19>()
            {
                let _ = core19.SetMemoryUsageTargetLevel(level);
            }
        }
    });
}

#[cfg(not(windows))]
fn webview_memory_low(_app: &AppHandle, _low: bool) {}

/// Started in the tray by autostart and the window was not opened yet: no window is
/// not a reason to exit even when "close to tray" is off.
static STARTED_HIDDEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Shows the main window, creating it again if it was closed to the tray (SC-006: the
/// WebView is not kept alive in the tray, it holds most of the memory). `true` = the
/// window was created now, its page is not listening to events yet.
pub(crate) fn show_main(app: &AppHandle) -> bool {
    let mut created = false;
    let window = match app.get_webview_window("main") {
        Some(w) => w,
        None => {
            let Some(cfg) = app.config().app.windows.iter().find(|w| w.label == "main") else {
                return false;
            };
            created = true;
            match tauri::WebviewWindowBuilder::from_config(app, cfg).and_then(|b| b.build()) {
                Ok(w) => {
                    if let Some(p) = profile() {
                        let _ = w.set_title(&format!("qBitLocal [{p}]"));
                    }
                    w
                }
                Err(e) => {
                    tracing::warn!("failed to open the window: {e}");
                    return false;
                }
            }
        }
    };
    STARTED_HIDDEN.store(false, std::sync::atomic::Ordering::Relaxed);
    let _ = window.unminimize();
    let _ = window.show();
    let _ = window.set_focus();
    created
}

/// Forwards core events to the UI (contracts/ipc.md) and shows the completion notification.
async fn forward_events(app: AppHandle, node: Node) {
    let mut rx = node.subscribe();
    loop {
        let event = match rx.recv().await {
            Ok(e) => e,
            Err(RecvError::Lagged(n)) => {
                tracing::debug!("ui event forwarder lagged by {n}");
                continue;
            }
            Err(RecvError::Closed) => break,
        };
        let res = match event {
            CoreEvent::TransferProgress(items) => app.emit("transfer://progress", items),
            CoreEvent::TransferState { id, state, error } => {
                if state == "Completed" {
                    notify_completed(&app, &node, &id).await;
                }
                app.emit("transfer://state", json!({ "id": id, "state": state, "error": error }))
            }
            CoreEvent::PeersUpdate { id, peers } => {
                app.emit("peers://update", json!({ "id": id, "peers": peers }))
            }
            CoreEvent::RoomEvent(v) => {
                if v["dm"].is_string() {
                    notify_dm_message(&app, &node, &v);
                } else {
                    notify_room_message(&app, &node, &v);
                }
                app.emit("room://event", v)
            }
            CoreEvent::FriendUpdate(v) => {
                // The core sends the id only; the UI gets the full FriendDto.
                let id = v["endpoint_id"].as_str().unwrap_or_default();
                match node.friend_get(id) {
                    Ok(friend) => app.emit("friend://update", friend),
                    Err(_) => Ok(()),
                }
            }
            CoreEvent::FriendRemoved { endpoint_id } => {
                app.emit("friend://removed", json!({ "endpoint_id": endpoint_id }))
            }
            CoreEvent::FriendPending(v) => app.emit("friend://pending", v),
            CoreEvent::DmDelivered { id, event_ids } => {
                app.emit("room://delivered", json!({ "id": id, "event_ids": event_ids }))
            }
            CoreEvent::DmCaughtUp { friend, count } => {
                notify_dm_caught_up(&app, &node, &friend, count);
                Ok(())
            }
            CoreEvent::RoomPresence { id, online } => {
                app.emit("room://presence", json!({ "id": id, "online": online }))
            }
            CoreEvent::NetStatus {
                online,
                relay_url,
                home_relay,
                direct_addrs_count,
            } => app.emit(
                "net://status",
                json!({
                    "online": online,
                    "relay_url": relay_url,
                    "home_relay": home_relay,
                    "direct_addrs_count": direct_addrs_count,
                }),
            ),
        };
        if let Err(e) = res {
            tracing::warn!("emit to ui failed: {e}");
        }
    }
}

async fn notify_completed(app: &AppHandle, node: &Node, id: &str) {
    if !node.settings().notifications {
        return;
    }
    let Ok(list) = node.list_downloads().await else {
        return;
    };
    let Some(rec) = list.into_iter().find(|r| id_to_hex(&r.id) == id) else {
        return; // a share, not a download
    };
    let name = InviteV1::decode(&rec.invite).map_or_else(|_| id.to_string(), |i| i.name);
    let ru = matches!(node.settings().language, qbl_core::settings::Language::Ru);
    let title = if ru { "Загрузка завершена" } else { "Download complete" };
    if let Err(e) = app.notification().builder().title(title).body(name).show() {
        tracing::warn!("notification failed: {e}");
    }
}

/// A fresh chat message of someone else while the window is not focused.
fn notify_room_message(app: &AppHandle, node: &Node, ev: &serde_json::Value) {
    if !node.settings().notifications || ev["mine"] == true || ev["body"]["type"] != "Chat" {
        return;
    }
    // Catch-up after being offline brings old messages: do not notify them.
    let fresh = ev["wall_time"]
        .as_u64()
        .is_some_and(|t| qbl_now().saturating_sub(t) < 120);
    let focused = app
        .get_webview_window("main")
        .and_then(|w| w.is_focused().ok())
        .unwrap_or(false);
    if !fresh || focused {
        return;
    }
    let room = ev["room"].as_str().unwrap_or_default();
    let room_name = node
        .room_list()
        .ok()
        .and_then(|l| l.into_iter().find(|r| r.id == room))
        .map(|r| r.name)
        .unwrap_or_default();
    let author = ev["author_nickname"].as_str().unwrap_or("?");
    let text: String = ev["body"]["text"].as_str().unwrap_or_default().chars().take(200).collect();
    if let Err(e) = app
        .notification()
        .builder()
        .title(room_name)
        .body(format!("{author}: {text}"))
        .show()
    {
        tracing::warn!("notification failed: {e}");
    }
}

fn window_focused(app: &AppHandle) -> bool {
    app.get_webview_window("main")
        .and_then(|w| w.is_focused().ok())
        .unwrap_or(false)
}

fn friend_name(node: &Node, endpoint_id: &str) -> String {
    node.friend_get(endpoint_id)
        .map(|f| f.alias.unwrap_or(f.nickname))
        .unwrap_or_default()
}

/// A live chat message of a friend (research R8): no age check, catch-up is summarized
/// by [`notify_dm_caught_up`].
fn notify_dm_message(app: &AppHandle, node: &Node, ev: &serde_json::Value) {
    if !node.settings().notifications
        || ev["mine"] == true
        || ev["live"] != true
        || ev["body"]["type"] != "Chat"
        || window_focused(app)
    {
        return;
    }
    let name = friend_name(node, ev["dm"].as_str().unwrap_or_default());
    let text: String = ev["body"]["text"].as_str().unwrap_or_default().chars().take(200).collect();
    if let Err(e) = app.notification().builder().title(name).body(text).show() {
        tracing::warn!("notification failed: {e}");
    }
}

/// One notification for the messages a friend wrote while we were away.
fn notify_dm_caught_up(app: &AppHandle, node: &Node, friend: &str, count: u32) {
    if !node.settings().notifications || count == 0 || window_focused(app) {
        return;
    }
    let ru = node.settings().language == qbl_core::settings::Language::Ru;
    let body = if ru {
        format!("Новых сообщений: {count}")
    } else {
        format!("New messages: {count}")
    };
    if let Err(e) = app.notification().builder().title(friend_name(node, friend)).body(body).show() {
        tracing::warn!("notification failed: {e}");
    }
}

fn qbl_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

/// Logs to stderr and to `<data>/logs/qbitlocal.log.<date>` (daily, last 7 files).
/// Messages, room keys and invites are never logged by the core.
fn init_logging(profile: Option<&str>) -> Option<tracing_appender::non_blocking::WorkerGuard> {
    use tracing_subscriber::prelude::*;
    use tracing_subscriber::{EnvFilter, fmt};
    let filter = || {
        EnvFilter::try_from_default_env()
            .unwrap_or_else(|_| EnvFilter::new("info,iroh=warn,iroh_blobs=warn,iroh_gossip=warn,pkarr=warn"))
    };
    // Same folder as `app_data_dir()` of Tauri on Windows.
    let dir = std::env::var_os("APPDATA")
        .map(|d| with_profile(PathBuf::from(d).join("com.qbitlocal.app"), profile).join("logs"));
    let file = dir.and_then(|dir| {
        tracing_appender::rolling::Builder::new()
            .rotation(tracing_appender::rolling::Rotation::DAILY)
            .filename_prefix("qbitlocal")
            .filename_suffix("log")
            .max_log_files(7)
            .build(dir)
            .ok()
    });
    let (file_layer, guard) = match file {
        Some(appender) => {
            let (writer, guard) = tracing_appender::non_blocking(appender);
            let layer = fmt::layer().with_ansi(false).with_writer(writer).with_filter(filter());
            (Some(layer), Some(guard))
        }
        None => (None, None),
    };
    tracing_subscriber::registry()
        .with(fmt::layer().with_filter(filter()))
        .with(file_layer)
        .init();
    guard
}

fn main() {
    let profile = profile();
    let _log_guard = init_logging(profile.as_deref());
    if let (Some(p), Some(local)) = (&profile, std::env::var_os("LOCALAPPDATA")) {
        // Two WebView2 instances cannot share one user data folder.
        let dir = PathBuf::from(local).join("com.qbitlocal.app").join("profiles").join(p).join("webview");
        // SAFETY: called at the start of main, before any other thread is spawned.
        unsafe { std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", dir) };
    }

    let mut builder = tauri::Builder::default();
    // A profiled instance is a second copy for testing; it must not hand over to the first.
    if profile.is_none() {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            let created = show_main(app);
            if let Some(text) = invite_from_args(&args) {
                // A new page reads the pending invite on load; a running one gets the event.
                if created {
                    if let Some(state) = app.try_state::<AppState>()
                        && let Ok(mut p) = state.pending_invite.lock()
                    {
                        *p = Some(text);
                    }
                } else {
                    let _ = app.emit("app://open-invite", json!({ "text": text }));
                }
            }
        }));
    }

    let app = builder
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            Some(vec!["--minimized"]),
        ))
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(move |app| {
            let paths = app.path();
            let data_dir = with_profile(paths.app_data_dir()?, profile.as_deref());
            let config_dir = with_profile(paths.app_config_dir()?, profile.as_deref());
            let node = tauri::async_runtime::block_on(Node::start(NodeConfig::new(
                data_dir, config_dir,
            )))
            .map_err(|e| format!("failed to start the node: {e}"))?;

            tauri::async_runtime::spawn(forward_events(app.handle().clone(), node.clone()));
            app.manage(AppState {
                node,
                pending_invite: Mutex::new(invite_from_args(std::env::args())),
            });

            tray::setup(app.handle());
            if let Some(window) = app.get_webview_window("main") {
                if let Some(p) = &profile {
                    let _ = window.set_title(&format!("qBitLocal [{p}]"));
                }
                // Autostart passes `--minimized`: start in the tray if the user wants it.
                let start_hidden = std::env::args().any(|a| a == "--minimized")
                    && app.state::<AppState>().node.settings().start_minimized;
                if start_hidden {
                    STARTED_HIDDEN.store(true, std::sync::atomic::Ordering::Relaxed);
                    let _ = window.destroy();
                }
            }
            Ok(())
        })
        // Closing the window to the tray really closes it (the WebView is freed); the app
        // keeps running because the exit is prevented below.
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::Focused(focused) = event
                && window.label() == "main"
            {
                webview_memory_low(window.app_handle(), !focused);
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::identity_get,
            commands::identity_set_nickname,
            commands::settings_get,
            commands::settings_set,
            commands::net_status,
            commands::app_pending_invite,
            commands::app_restart_required,
            commands::app_restart,
            commands::update_check,
            commands::update_install,
            commands::share_create,
            commands::share_cancel_create,
            commands::share_list,
            commands::share_pause,
            commands::share_resume,
            commands::share_stop,
            commands::share_invite,
            commands::share_save_invite,
            commands::invite_read_file,
            commands::invite_inspect,
            commands::download_start,
            commands::download_list,
            commands::download_pause,
            commands::download_resume,
            commands::download_remove,
            commands::download_open_folder,
            commands::peers_of,
            commands::peers_watch,
            commands::room_create,
            commands::room_join,
            commands::room_list,
            commands::room_leave,
            commands::room_messages,
            commands::room_send,
            commands::room_share_file,
            commands::room_download_file,
            commands::room_remove_file,
            commands::room_files,
            commands::room_presence,
            commands::room_mark_read,
            commands::friend_code_create,
            commands::friend_code_list,
            commands::friend_code_revoke,
            commands::friend_add,
            commands::friend_pending,
            commands::friend_pending_cancel,
            commands::friend_list,
            commands::friend_rename,
            commands::friend_remove,
        ])
        .build(tauri::generate_context!())
        .expect("failed to build the app");

    app.run(|app, event| match event {
        // The last window closed (no explicit exit code): stay in the tray if wanted.
        RunEvent::ExitRequested { code: None, api, .. } => {
            let to_tray = app
                .try_state::<AppState>()
                .is_some_and(|s| s.node.settings().close_to_tray);
            if to_tray || STARTED_HIDDEN.load(std::sync::atomic::Ordering::Relaxed) {
                api.prevent_exit();
            }
        }
        RunEvent::Exit => {
            if let Some(state) = app.try_state::<AppState>() {
                tauri::async_runtime::block_on(state.node.shutdown());
            }
        }
        _ => {}
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_unrelated_args() {
        assert_eq!(invite_from_args(["app", "--minimized", "foo.txt"]), None);
    }

    #[test]
    fn rejects_bad_link() {
        assert_eq!(invite_from_args(["app", "qbl://invite/garbage"]), None);
    }

    fn temp_file(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("qbl-test-{}-{name}", std::process::id()))
    }

    fn sample_contents() -> String {
        let invite = InviteV1::new([7; 32], "x".into(), 1, 1, vec![], 1);
        format!("{}\nqbl-list1:abc\n", invite.encode())
    }

    #[test]
    fn returns_the_whole_qbl_file() {
        let path = temp_file("whole.QBL");
        std::fs::write(&path, sample_contents()).unwrap();
        let got = invite_from_args(["app".to_string(), path.display().to_string()]);
        let _ = std::fs::remove_file(&path);
        assert_eq!(got, Some(sample_contents()));
    }

    #[test]
    fn rejects_wrong_extension() {
        let path = temp_file("invite.txt");
        std::fs::write(&path, sample_contents()).unwrap();
        let got = commands::read_invite_file(&path);
        let _ = std::fs::remove_file(&path);
        assert!(matches!(got, Err(qbl_core::CoreError::InvalidInvite(_))));
    }

    #[test]
    fn rejects_oversize_file() {
        let path = temp_file("big.qbl");
        std::fs::File::create(&path)
            .unwrap()
            .set_len(qbl_core::invite_file::MAX_FILE_BYTES + 1)
            .unwrap();
        let got = commands::read_invite_file(&path);
        let _ = std::fs::remove_file(&path);
        assert!(matches!(got, Err(qbl_core::CoreError::InvalidInvite(_))));
    }
}
