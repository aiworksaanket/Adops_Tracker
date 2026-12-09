mod commands;
mod instance;
#[cfg(debug_assertions)]
mod dev_config;
mod state;
mod sync_worker;

use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{Emitter, Manager, WindowEvent};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};
use tracker_core::{import_clipboard, launch_needs_settings, KeyStatus};

use crate::state::AppState;

#[derive(Clone, Serialize)]
struct PanelOpen {
    subjects: Vec<String>,
    note: Option<String>,
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    if !instance::claim_single_instance() {
        return;
    }
    instance::ensure_launch_at_login();
    tauri::Builder::default()
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(
            tauri_plugin_window_state::Builder::new()
                .with_state_flags(tauri_plugin_window_state::StateFlags::POSITION)
                .build(),
        )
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
                let _ = window.set_shadow(false);
                let _ = window.set_effects(None::<tauri::utils::config::WindowEffectsConfig>);
                if let Ok(icon) =
                    tauri::image::Image::from_bytes(include_bytes!("../icons/128x128.png"))
                {
                    let _ = window.set_icon(icon);
                }
                let hidden = window.clone();
                window.on_window_event(move |event| match event {
                    WindowEvent::CloseRequested { api, .. } => {
                        api.prevent_close();
                        commands::hide_panel(hidden.app_handle().clone());
                    }
                    WindowEvent::Resized(size) => {
                        if size.width > 80
                            && size.height > 80
                            && hidden.is_visible().unwrap_or(false)
                        {
                            let _ = ensure_on_screen(&hidden);
                        }
                    }
                    _ => {}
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
            if let Ok(icon) = tauri::image::Image::from_bytes(include_bytes!("../icons/32x32.png"))
            {
                tray = tray.icon(icon);
            } else if let Some(icon) = app.default_window_icon() {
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
            let cue_app = app.handle().clone();
            std::thread::spawn(move || loop {
                std::thread::sleep(std::time::Duration::from_secs(15));
                if let Some(window) = cue_app.get_webview_window("panel") {
                    let _ = window.emit("cue-tick", ());
                }
            });
            if needs_setup {
                open_settings(app.handle());
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::session,
            commands::save_tasks,
            commands::hide_panel,
            commands::hold_panel,
            commands::save_associate,
            commands::save_connection,
            commands::store_key,
            commands::history,
            commands::save_edit,
            commands::delete_entry,
            commands::retry_entry,
            commands::end_of_day,
            commands::copy_text,
            instance::launch_at_login,
            instance::set_launch_at_login
        ])
        .run(tauri::generate_context!())
        .expect("AdOps Work Tracker failed to start");
}

fn setup_incomplete(state: &AppState) -> bool {
    let mut credentials = match state.credentials.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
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
        let _ = ensure_on_screen(&window);
        let _ = window.set_focus();
        let _ = app.emit_to("panel", "focus-minutes", ());
        return;
    }
    let text = app.clipboard().read_text().unwrap_or_default();
    let imported = import_clipboard(&text);
    reveal(app, &window, imported.lines, imported.note);
}

fn open_eod(app: &tauri::AppHandle) {
    let Some(window) = app.get_webview_window("panel") else {
        return;
    };
    show_panel(&window);
    let _ = app.emit_to("panel", "show-eod", ());
}

fn open_history(app: &tauri::AppHandle) {
    let Some(window) = app.get_webview_window("panel") else {
        return;
    };
    show_panel(&window);
    let _ = app.emit_to("panel", "show-history", ());
}

fn open_settings(app: &tauri::AppHandle) {
    let Some(window) = app.get_webview_window("panel") else {
        return;
    };
    show_panel(&window);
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
    reveal(app, &window, Vec::new(), None);
}

fn reveal(
    app: &tauri::AppHandle,
    window: &tauri::WebviewWindow,
    subjects: Vec<String>,
    note: Option<String>,
) {
    show_panel(window);
    let _ = app.emit_to("panel", "panel-open", PanelOpen { subjects, note });
}

static PLACED_DEFAULT: AtomicBool = AtomicBool::new(false);

fn show_panel(window: &tauri::WebviewWindow) {
    instance::release_panel();
    if !PLACED_DEFAULT.swap(true, Ordering::SeqCst) && !saved_state_exists(window) {
        let _ = place_on_right(window);
    }
    let _ = ensure_on_screen(window);
    let _ = window.show();
    let _ = window.set_focus();
}

fn saved_state_exists(window: &tauri::WebviewWindow) -> bool {
    window
        .app_handle()
        .path()
        .app_config_dir()
        .map(|dir| dir.join(tauri_plugin_window_state::DEFAULT_FILENAME).is_file())
        .unwrap_or(false)
}

fn place_on_right(window: &tauri::WebviewWindow) -> tauri::Result<()> {
    let monitor = match window.current_monitor()? {
        Some(monitor) => monitor,
        None => match window.primary_monitor()? {
            Some(monitor) => monitor,
            None => return Ok(()),
        },
    };
    let origin = monitor.position();
    let screen = monitor.size();
    let margin = (16.0 * monitor.scale_factor()).round() as i32;
    let win = window.outer_size()?;
    let x = origin.x + screen.width as i32 - win.width as i32 - margin;
    let y = origin.y + ((screen.height as i32 - win.height as i32) / 2).max(margin);
    window.set_position(tauri::PhysicalPosition::new(x.max(origin.x), y))?;
    Ok(())
}

fn ensure_on_screen(window: &tauri::WebviewWindow) -> tauri::Result<()> {
    let pos = window.outer_position()?;
    let size = window.outer_size()?;
    if size.width < 2 || size.height < 2 {
        return Ok(());
    }
    let monitors = window.available_monitors()?;
    if monitors.is_empty() {
        return Ok(());
    }

    let mut best_index = 0usize;
    let mut best_area = 0i64;
    let mut best_span = (0i32, 0i32);
    for (index, monitor) in monitors.iter().enumerate() {
        let span = overlap_span(pos, size, monitor);
        let area = span.0 as i64 * span.1 as i64;
        if area > best_area {
            best_area = area;
            best_span = span;
            best_index = index;
        }
    }

    let need_w = (size.width as i32 / 2).clamp(80, 220);
    let need_h = (size.height as i32 / 3).clamp(64, 180);
    if best_span.0 >= need_w && best_span.1 >= need_h {
        return Ok(());
    }

    let monitor = if best_area > 0 {
        monitors.into_iter().nth(best_index)
    } else {
        window.primary_monitor()?
    };
    let Some(monitor) = monitor else {
        return Ok(());
    };
    clamp_onto(window, &monitor)
}

fn clamp_onto(window: &tauri::WebviewWindow, monitor: &tauri::Monitor) -> tauri::Result<()> {
    let origin = monitor.position();
    let area = monitor.size();
    let size = window.outer_size()?;
    let margin = (16.0 * monitor.scale_factor()).round() as i32;
    let min_x = origin.x + margin;
    let min_y = origin.y + margin;
    let max_x = (origin.x + area.width as i32 - size.width as i32 - margin).max(min_x);
    let max_y = (origin.y + area.height as i32 - size.height as i32 - margin).max(min_y);
    let pos = window.outer_position()?;
    let x = pos.x.clamp(min_x, max_x);
    let y = pos.y.clamp(min_y, max_y);
    if x != pos.x || y != pos.y {
        window.set_position(tauri::PhysicalPosition::new(x, y))?;
    }
    Ok(())
}

fn overlap_span(
    pos: tauri::PhysicalPosition<i32>,
    size: tauri::PhysicalSize<u32>,
    monitor: &tauri::Monitor,
) -> (i32, i32) {
    let origin = monitor.position();
    let area = monitor.size();
    let right = pos.x.saturating_add(size.width as i32);
    let bottom = pos.y.saturating_add(size.height as i32);
    let monitor_right = origin.x.saturating_add(area.width as i32);
    let monitor_bottom = origin.y.saturating_add(area.height as i32);
    let width = right.min(monitor_right) - pos.x.max(origin.x);
    let height = bottom.min(monitor_bottom) - pos.y.max(origin.y);
    (width.max(0), height.max(0))
}
