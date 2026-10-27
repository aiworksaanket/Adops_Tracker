use std::thread;
use std::time::Duration;

use chrono::Utc;
use tauri::{AppHandle, Emitter, Manager};
use tracker_core::{
    dismiss_retired_footer_notice, flush_pending, prepare_sync, sync_after_month_tabs, Clock,
    GoogleSheet, SecretKey, SystemClock, TEST_SPREADSHEET_ID,
};

use crate::state::AppState;

pub fn spawn(app: AppHandle) {
    thread::spawn(move || loop {
        run_once(&app);
        thread::sleep(Duration::from_secs(2));
    });
}

fn run_once(app: &AppHandle) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    if dismiss_retired_footer_notice(state.tracker.database()).unwrap_or(false)
        || prepare_sync(state.tracker.database()).unwrap_or(false)
    {
        let _ = app.emit_to("panel", "sync-updated", ());
    }
    let key = {
        let Ok(mut credentials) = state.credentials.lock() else {
            return;
        };
        let Ok(ready) = credentials.readiness() else {
            return;
        };
        if !ready.ready {
            return;
        }
        let Ok(Some(spreadsheet_id)) = credentials.spreadsheet_id() else {
            return;
        };
        if spreadsheet_id != TEST_SPREADSHEET_ID {
            let message = "Sync is limited to the test sheet until you switch.";
            let current = state.tracker.database().sync_notice().ok().flatten();
            if current.as_deref() != Some(message) {
                let _ = state.tracker.database().set_sync_notice(Some(message));
                let _ = app.emit_to("panel", "sync-updated", ());
            }
            return;
        }
        match credentials.load_key() {
            Ok(key) => key,
            Err(_) => return,
        }
    };
    let changed = match sync_with_key(state.tracker.database(), key) {
        Ok(changed) => changed,
        Err(message) => {
            let _ = state.tracker.database().set_sync_notice(Some(&message));
            true
        }
    };
    if changed {
        let _ = app.emit_to("panel", "sync-updated", ());
    }
}

fn sync_with_key(db: &tracker_core::Database, key: SecretKey) -> Result<bool, String> {
    let mut sheet = GoogleSheet::connect(TEST_SPREADSHEET_ID, key.expose())
        .map_err(|error| error.to_string())?;
    drop(key);
    let work_date = SystemClock.work_date();
    if let Some(name) = db.configured_associate().map_err(|error| error.to_string())? {
        return sync_after_month_tabs(db, &mut sheet, &name, work_date, Utc::now())
            .map_err(|error| error.to_string());
    }
    let outcomes = flush_pending(db, &mut sheet, Utc::now()).map_err(|error| error.to_string())?;
    Ok(!outcomes.is_empty())
}
