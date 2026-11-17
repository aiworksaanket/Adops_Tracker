use std::thread;
use std::time::{Duration, Instant};

use chrono::Utc;
use tauri::{AppHandle, Emitter, Manager};
use tracker_core::{
    dismiss_retired_footer_notice, flush_pending, is_sheet_quota, prepare_sync, sync_after_month_tabs,
    Clock, GoogleSheet, MonthTabCheck, MonthTabGate, SecretKey, SystemClock, TEST_SPREADSHEET_ID,
};

use crate::state::AppState;

/// After a Sheets quota error, stay quiet long enough for the per-minute limit to reset.
const QUOTA_PAUSE: Duration = Duration::from_secs(60);

struct SheetPace {
    month_tabs: MonthTabGate,
    quiet_until: Option<Instant>,
}

pub fn spawn(app: AppHandle) {
    thread::spawn(move || {
        let mut pace = SheetPace {
            month_tabs: MonthTabGate::new(),
            quiet_until: None,
        };
        loop {
            run_once(&app, &mut pace);
            thread::sleep(Duration::from_secs(2));
        }
    });
}

fn run_once(app: &AppHandle, pace: &mut SheetPace) {
    if pace.quiet_until.is_some_and(|until| Instant::now() < until) {
        return;
    }
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    if let Some(name) = state
        .tracker
        .database()
        .configured_associate()
        .ok()
        .flatten()
    {
        if pace.month_tabs.begin(&name, SystemClock.work_date(), Instant::now()) == MonthTabCheck::Waiting
        {
            return;
        }
    }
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
    let changed = match sync_with_key(state.tracker.database(), key, &mut pace.month_tabs) {
        Ok(changed) => changed,
        Err(message) => {
            if is_sheet_quota(&message) {
                pace.quiet_until = Some(Instant::now() + QUOTA_PAUSE);
            }
            let _ = state.tracker.database().set_sync_notice(Some(&message));
            true
        }
    };
    if state
        .tracker
        .database()
        .sync_notice()
        .ok()
        .flatten()
        .is_some_and(|notice| is_sheet_quota(&notice))
    {
        pace.quiet_until = Some(Instant::now() + QUOTA_PAUSE);
    }
    if changed {
        let _ = app.emit_to("panel", "sync-updated", ());
    }
}

fn sync_with_key(
    db: &tracker_core::Database,
    key: SecretKey,
    month_tabs: &mut MonthTabGate,
) -> Result<bool, String> {
    let mut sheet = GoogleSheet::connect(TEST_SPREADSHEET_ID, key.expose())
        .map_err(|error| error.to_string())?;
    drop(key);
    let work_date = SystemClock.work_date();
    let now = Utc::now();
    if let Some(name) = db.configured_associate().map_err(|error| error.to_string())? {
        match month_tabs.begin(&name, work_date, Instant::now()) {
            MonthTabCheck::Waiting => return Ok(false),
            MonthTabCheck::Ready => {
                let outcomes =
                    flush_pending(db, &mut sheet, now).map_err(|error| error.to_string())?;
                return Ok(!outcomes.is_empty());
            }
            MonthTabCheck::Check => {
                let changed = sync_after_month_tabs(db, &mut sheet, &name, work_date, now)
                    .map_err(|error| error.to_string())?;
                let notice = db.sync_notice().ok().flatten();
                month_tabs.record(&name, work_date, notice.as_deref(), Instant::now());
                return Ok(changed);
            }
        }
    }
    let outcomes = flush_pending(db, &mut sheet, now).map_err(|error| error.to_string())?;
    Ok(!outcomes.is_empty())
}
