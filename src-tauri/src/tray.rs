//! Tray icon (T056): Open, Pause all / Resume all, Quit. The icon itself is declared in
//! `tauri.conf.json` (`app.trayIcon`, id `main`), the menu is built here.

use qbl_core::settings::Language;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconEvent};
use tauri::{AppHandle, Manager, Wry};

use crate::{AppState, show_main};

const OPEN: &str = "open";
const PAUSE: &str = "pause";
const QUIT: &str = "quit";

fn build_menu(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let state = app.state::<AppState>();
    let ru = matches!(state.node.settings().language, Language::Ru);
    let paused = state.node.is_paused_all();
    let (open, pause, quit) = match (ru, paused) {
        (true, false) => ("Открыть", "Пауза всего", "Выход"),
        (true, true) => ("Открыть", "Продолжить всё", "Выход"),
        (false, false) => ("Open", "Pause all", "Quit"),
        (false, true) => ("Open", "Resume all", "Quit"),
    };
    Menu::with_items(
        app,
        &[
            &MenuItem::with_id(app, OPEN, open, true, None::<&str>)?,
            &MenuItem::with_id(app, PAUSE, pause, true, None::<&str>)?,
            &MenuItem::with_id(app, QUIT, quit, true, None::<&str>)?,
        ],
    )
}

/// Rebuilds the menu (language or pause state changed).
pub fn refresh(app: &AppHandle) {
    if let Some(tray) = app.tray_by_id("main") {
        match build_menu(app) {
            Ok(menu) => {
                let _ = tray.set_menu(Some(menu));
            }
            Err(e) => tracing::warn!("tray menu: {e}"),
        }
    }
}

pub fn setup(app: &AppHandle) {
    let Some(tray) = app.tray_by_id("main") else {
        tracing::warn!("tray icon `main` is missing in tauri.conf.json");
        return;
    };
    let _ = tray.set_show_menu_on_left_click(false);
    refresh(app);
    tray.on_menu_event(|app, event| match event.id().as_ref() {
        OPEN => {
            show_main(app);
        }
        PAUSE => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let node = app.state::<AppState>().node.clone();
                let res = if node.is_paused_all() {
                    node.resume_all().await
                } else {
                    node.pause_all().await
                };
                if let Err(e) = res {
                    tracing::warn!("pause/resume all: {e}");
                }
                refresh(&app);
            });
        }
        QUIT => app.exit(0),
        _ => {}
    });
    tray.on_tray_icon_event(|tray, event| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = event
        {
            show_main(tray.app_handle());
        }
    });
}
