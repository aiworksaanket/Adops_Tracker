mod commands;
#[cfg(debug_assertions)]
mod dev_config;
mod state;
mod sync_worker;

use serde::Serialize;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{Emitter, Manager, WindowEvent};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};
use tracker_core::{launch_needs_settings, parse_clipboard, KeyStatus, ParsedClipboard};

use crate::state::AppState;

#[derive(Clone, Serialize)]
struct PanelOpen {
    subjects: Vec<String>,
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .setup(|app| {
            let opened = AppState::open()?;
            {
                let credentials = opened.credentials.lock().map_err(|_| {
                    tracker_core::Error::Sheet("Settings could not be opened.".into())
                })?;
                credentials.apply_defaults()?;
            }
            #[cfg(debug_assertions)]
            dev_config::apply_if_settings_empty(&opened);
            let needs_setup = setup_incomplete(&opened);
            app.manage(opened);

            if let Some(window) = app.get_webview_window("panel") {
                let hidden = window.clone();
                window.on_window_event(move |event| {
                    if let WindowEvent::CloseRequested { api, .. } = event {
                        api.prevent_close();
                        let _ = hidden.hide();
                    }
                });
            }

            let show = MenuItem::with_id(app, "show", "Show panel", true, None::<&str>)?;
            let history = MenuItem::with_id(app, "history", "History", true, None::<&str>)?;
            let eod = MenuItem::with_id(app, "eod", "Generate EOD Summary", true, None::<&str>)?;
            let settings = MenuItem::with_id(app, "settings", "Settings", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show, &history, &eod, &settings, &quit])?;
            let mut tray = TrayIconBuilder::new()
                .menu(&menu)
                .tooltip("AdOps Work Tracker")
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "show" => open_blank(app),
                    "history" => open_history(app),
                    "eod" => open_eod(app),
                    "settings" => open_settings(app),
                    "quit" => app.exit(0),
                    _ => {}
                });
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.build(app)?;

            let shortcut = Shortcut::new(Some(Modifiers::SHIFT), Code::KeyZ);
            if let Err(error) =
                app.global_shortcut()
                    .on_shortcut(shortcut, |app, _shortcut, event| {
                        if event.state == ShortcutState::Pressed {
                            open_from_shortcut(app);
                        }
                    })
            {
                eprintln!("Shift+Z could not be registered: {error}");
                let _ = app.emit("shortcut-unavailable", ());
            }
            sync_worker::spawn(app.handle().clone());
            if needs_setup {
                open_settings(app.handle());
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::session,
            commands::save_tasks,
            commands::hide_panel,
            commands::save_associate,
            commands::save_connection,
            commands::store_key,
            commands::history,
            commands::save_edit,
            commands::delete_entry,
            commands::retry_entry,
            commands::end_of_day,
            commands::copy_text
        ])
        .run(tauri::generate_context!())
        .expect("AdOps Work Tracker failed to start");
}

fn setup_incomplete(state: &AppState) -> bool {
    let Ok(mut credentials) = state.credentials.lock() else {
        return true;
    };
    launch_needs_settings(
        state.tracker.associate_name().ok().flatten().as_deref(),
        credentials
            .service_account_email()
            .ok()
            .flatten()
            .as_deref(),
        credentials.sheet_link().ok().flatten().as_deref(),
        credentials.key_status().ok() == Some(KeyStatus::Available),
    )
}

fn open_from_shortcut(app: &tauri::AppHandle) {
    let Some(window) = app.get_webview_window("panel") else {
        return;
    };
    if window.is_visible().unwrap_or(false) {
        let _ = window.set_focus();
        return;
    }
    let text = app.clipboard().read_text().unwrap_or_default();
    let subjects = match parse_clipboard(&text) {
        ParsedClipboard::Blank => Vec::new(),
        ParsedClipboard::Single(line) => vec![line],
        ParsedClipboard::Multiple(lines) => lines,
    };
    reveal(app, &window, subjects);
}

fn open_eod(app: &tauri::AppHandle) {
    let Some(window) = app.get_webview_window("panel") else {
        return;
    };
    let _ = place_on_right(&window);
    let _ = window.show();
    let _ = window.set_focus();
    let _ = app.emit_to("panel", "show-eod", ());
}

fn open_history(app: &tauri::AppHandle) {
    let Some(window) = app.get_webview_window("panel") else {
        return;
    };
    let _ = place_on_right(&window);
    let _ = window.show();
    let _ = window.set_focus();
    let _ = app.emit_to("panel", "show-history", ());
}

fn open_settings(app: &tauri::AppHandle) {
    let Some(window) = app.get_webview_window("panel") else {
        return;
    };
    let _ = place_on_right(&window);
    let _ = window.show();
    let _ = window.set_focus();
    let _ = app.emit_to("panel", "show-settings", ());
}

fn open_blank(app: &tauri::AppHandle) {
    let Some(window) = app.get_webview_window("panel") else {
        return;
    };
    if window.is_visible().unwrap_or(false) {
        let _ = window.set_focus();
        let _ = app.emit_to("panel", "show-entry", ());
        return;
    }
    reveal(app, &window, Vec::new());
}

fn reveal(app: &tauri::AppHandle, window: &tauri::WebviewWindow, subjects: Vec<String>) {
    let _ = place_on_right(window);
    let _ = window.show();
    let _ = window.set_focus();
    let _ = app.emit_to("panel", "panel-open", PanelOpen { subjects });
}

fn place_on_right(window: &tauri::WebviewWindow) -> tauri::Result<()> {
    let monitor = match window.current_monitor()? {
        Some(monitor) => monitor,
        None => match window.primary_monitor()? {
            Some(monitor) => monitor,
            None => return Ok(()),
        },
    };
    let screen = monitor.size();
    let margin = (16.0 * monitor.scale_factor()).round() as i32;
    let win = window.outer_size()?;
    let x = screen.width as i32 - win.width as i32 - margin;
    let y = ((screen.height as i32 - win.height as i32) / 2).max(margin);
    window.set_position(tauri::PhysicalPosition::new(x.max(0), y))?;
    Ok(())
}
