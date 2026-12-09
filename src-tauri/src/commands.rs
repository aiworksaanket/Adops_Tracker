use chrono::NaiveDate;
use serde::Serialize;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_window_state::{AppHandleExt, StateFlags};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tracker_core::{
    find_associate_tab, format_sheet_date, match_dropdown_option, month_abbrev, prepare_sync,
    previous_month, Clock, DailyLimitOutcome, EditInput, Error, Field, GoogleSheet, LimitBand,
    Platform, Removal, RowTemplate, SaveOutcome, SheetPort, SyncStatus, SystemClock, TaskInput,
    TaskType,
    DAILY_TARGET_MINUTES,
    DAILY_WARNING_MINUTES, TEST_SPREADSHEET_ID,
};
use zeroize::Zeroize;

use crate::state::AppState;

#[tauri::command]
pub fn hold_panel(_held: bool) {}

#[derive(serde::Deserialize)]
pub struct TaskPayload {
    subject_line: String,
    platform: String,
    minutes: String,
    task_type: String,
    notes: String,
    eod_only: bool,
}

#[derive(Serialize)]
pub struct EntryDto {
    entry_id: String,
    subject_line: String,
    minutes: u32,
    sync_status: String,
    eod_only: bool,
}

#[derive(Serialize)]
pub struct SessionDto {
    associate: Option<String>,
    work_date: String,
    total_minutes: i64,
    remaining_minutes: i64,
    overage_minutes: i64,
    band: &'static str,
    warning_minutes: i64,
    target_minutes: i64,
    platforms: Vec<String>,
    task_types: Vec<String>,
    entries: Vec<EntryDto>,
    notice: Option<String>,
    email: Option<String>,
    sheet_link: Option<String>,
    key_saved: bool,
    share_instructions: &'static str,
}

#[derive(Serialize)]
pub struct LimitDto {
    current_total: i64,
    new_minutes: i64,
    projected_total: i64,
    remaining_minutes: i64,
    overage_minutes: i64,
    headline: Option<&'static str>,
}

#[derive(Serialize)]
pub struct FieldErrorDto {
    task_index: usize,
    field: &'static str,
    message: &'static str,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SaveResponse {
    Saved { pending: bool },
    NeedsConfirmation { limit: LimitDto },
    Blocked { limit: LimitDto },
    Invalid { errors: Vec<FieldErrorDto> },
    MissingAssociate { message: String },
    Failed { message: String },
}

#[tauri::command]
pub fn session(state: State<'_, AppState>) -> SessionDto {
    let tracker = &state.tracker;
    let work_date = SystemClock.work_date();
    let associate = tracker.associate_name().ok().flatten();
    let summary = associate
        .as_ref()
        .and_then(|_| tracker.day_summary(work_date).ok())
        .unwrap_or(tracker_core::DaySummary {
            total_minutes: 0,
            band: LimitBand::Normal,
            remaining_minutes: DAILY_TARGET_MINUTES,
            overage_minutes: 0,
        });
    let entries = tracker
        .history(work_date)
        .unwrap_or_default()
        .into_iter()
        .map(|entry| EntryDto {
            entry_id: entry.entry_id,
            subject_line: entry.subject_line,
            minutes: entry.minutes,
            sync_status: entry.sync_status.as_str().to_string(),
            eod_only: entry.eod_only,
        })
        .collect();
    let (email, sheet_link, key_saved) = connection_snapshot(&state);
    let choices = template_for_session(&state);
    let _ = prepare_sync(tracker.database());
    let queued = tracker.database().queued_count().unwrap_or(0);
    let failed = tracker.database().needs_review_count().unwrap_or(0);
    let stored = tracker.database().sync_notice().ok().flatten();
    let notice = if queued == 0 && failed == 0 {
        stored.filter(|text| !text.contains("Entry ID"))
    } else {
        stored
    }
    .or_else(|| {
        if !key_saved {
            Some("Sync has not started. Paste the service account key in Settings.".into())
        } else if email.is_none() || sheet_link.is_none() {
            Some(
                "Sync has not started. Add the service account email and the test sheet link in Settings."
                    .into(),
            )
        } else {
            None
        }
    });
    SessionDto {
        associate,
        work_date: format_sheet_date(work_date),
        total_minutes: summary.total_minutes,
        remaining_minutes: summary.remaining_minutes,
        overage_minutes: summary.overage_minutes,
        band: band_name(summary.band),
        warning_minutes: DAILY_WARNING_MINUTES,
        target_minutes: DAILY_TARGET_MINUTES,
        platforms: known_choices(
            choices.as_ref().map(|template| template.platform_options.clone()),
            &Platform::all().map(|item| item.as_str()),
        ),
        task_types: known_choices(
            choices.as_ref().map(|template| template.task_type_options.clone()),
            &TaskType::all().map(|item| item.as_str()),
        ),
        entries,
        notice,
        email,
        sheet_link,
        key_saved,
        share_instructions: tracker_core::SHEET_SHARE_INSTRUCTIONS,
    }
}

#[tauri::command]
pub fn save_tasks(
    state: State<'_, AppState>,
    tasks: Vec<TaskPayload>,
    acknowledge_daily_warning: bool,
) -> SaveResponse {
    let tracker = &state.tracker;
    let inputs: Vec<TaskInput> = tasks
        .into_iter()
        .map(|task| TaskInput {
            subject_line: task.subject_line,
            platform: task.platform,
            minutes: task.minutes,
            task_type: task.task_type,
            notes: task.notes,
            eod_only: task.eod_only,
        })
        .collect();
    match tracker.save_tasks(&inputs, acknowledge_daily_warning) {
        Ok(SaveOutcome::Saved(entries)) => SaveResponse::Saved {
            pending: entries.iter().any(|entry| entry.sync_status != SyncStatus::Synced),
        },
        Ok(SaveOutcome::NeedsConfirmation(limit)) => SaveResponse::NeedsConfirmation {
            limit: limit_dto(limit),
        },
        Ok(SaveOutcome::Blocked(limit)) => SaveResponse::Blocked {
            limit: limit_dto(limit),
        },
        Err(Error::Validation(failure)) => SaveResponse::Invalid {
            errors: failure
                .errors
                .into_iter()
                .map(|error| FieldErrorDto {
                    task_index: error.task_index,
                    field: field_name(error.field),
                    message: error.message,
                })
                .collect(),
        },
        Err(Error::MissingAssociate) => SaveResponse::MissingAssociate {
            message: Error::MissingAssociate.to_string(),
        },
        Err(error) => SaveResponse::Failed {
            message: error.to_string(),
        },
    }
}

#[tauri::command]
pub fn hide_panel(app: tauri::AppHandle) {
    let generation = crate::instance::dismiss_panel();
    let _ = app.save_window_state(StateFlags::POSITION);
    conceal(&app);
    std::thread::spawn(move || {
        // Windows can show the window again while the close click is still finishing.
        std::thread::sleep(std::time::Duration::from_millis(140));
        if !crate::instance::panel_still_dismissed(generation) {
            return;
        }
        conceal(&app);
    });
}

fn conceal(app: &tauri::AppHandle) {
    let Some(window) = app.get_webview_window("panel") else {
        return;
    };
    let _ = window.hide();
    #[cfg(windows)]
    if let Ok(hwnd) = window.hwnd() {
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::ShowWindow(
                hwnd.0 as windows_sys::Win32::Foundation::HWND,
                windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE,
            );
        }
    }
}

fn limit_dto(limit: DailyLimitOutcome) -> LimitDto {
    LimitDto {
        current_total: limit.current_total,
        new_minutes: limit.new_minutes,
        projected_total: limit.projected_total,
        remaining_minutes: limit.remaining_minutes,
        overage_minutes: limit.overage_minutes,
        headline: limit.band.headline(),
    }
}

fn band_name(band: LimitBand) -> &'static str {
    match band {
        LimitBand::Normal => "normal",
        LimitBand::Approaching => "approaching",
        LimitBand::Exceeded => "exceeded",
    }
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AssociateSave {
    Saved {
        name: String,
        message: String,
    },
    #[allow(dead_code)]
    NotInSheet {
        name: String,
    },
    #[allow(dead_code)]
    NotChecked {
        name: String,
        message: String,
    },
    ConfirmRename {
        name: String,
        count: i64,
        message: String,
    },
    Invalid {
        message: String,
    },
}

#[tauri::command]
pub fn save_associate(
    state: State<'_, AppState>,
    name: String,
    confirm_unlisted: bool,
    update_existing: bool,
) -> AssociateSave {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return AssociateSave::Invalid {
            message: "Enter an associate name.".into(),
        };
    }
    let (chosen, matched_message) = match lookup_associate(&state, trimmed) {
        Lookup::Matched(sheet_name) => {
            let message = format!("Matched existing associate: {sheet_name}");
            (sheet_name, message)
        }
        Lookup::Missing => {
            return AssociateSave::Invalid {
                message: "That name is not in the Associate dropdown.".into(),
            };
        }
        Lookup::NoTab(message) | Lookup::Unchecked(message) => {
            return AssociateSave::Invalid { message };
        }
    };
    let _ = confirm_unlisted;
    let current = state.tracker.associate_name().ok().flatten();
    let changed = current
        .as_deref()
        .is_some_and(|old| !old.trim().eq_ignore_ascii_case(chosen.trim()));
    if changed {
        let count = state
            .tracker
            .database()
            .count_entries_for_associate(current.as_deref().unwrap_or(""))
            .unwrap_or(0);
        if count > 0 && !update_existing {
            return AssociateSave::ConfirmRename {
                name: chosen,
                count,
                message: matched_message,
            };
        }
        if count > 0 {
            if let Err(error) = state
                .tracker
                .database()
                .rename_associate(current.as_deref().unwrap_or(""), &chosen)
            {
                return AssociateSave::Invalid {
                    message: error.to_string(),
                };
            }
        }
    }
    if let Err(error) = state.tracker.set_associate_name(&chosen) {
        return AssociateSave::Invalid {
            message: error.to_string(),
        };
    }
    let message = if changed && update_existing {
        format!("Update queued. {matched_message}")
    } else {
        matched_message
    };
    AssociateSave::Saved {
        name: chosen,
        message,
    }
}

#[tauri::command]
pub fn save_connection(
    state: State<'_, AppState>,
    email: String,
    sheet_link: String,
) -> Result<(), String> {
    let credentials = state
        .credentials
        .lock()
        .map_err(|_| "The connection could not be saved.".to_string())?;
    let saved = credentials
        .save_connection(&email, &sheet_link)
        .map_err(|error| error.to_string());
    drop(credentials);
    if saved.is_ok() {
        clear_sheet_choices(&state);
    }
    saved
}

#[tauri::command]
pub fn store_key(state: State<'_, AppState>, mut key_json: String) -> Result<(), String> {
    let result = {
        let mut credentials = state
            .credentials
            .lock()
            .map_err(|_| "The key could not be saved.".to_string())?;
        credentials.store_key(&key_json)
    };
    key_json.zeroize();
    if result.is_ok() {
        clear_sheet_choices(&state);
    }
    result.map_err(|error| error.to_string())
}

enum Lookup {
    Matched(String),
    Missing,
    NoTab(String),
    Unchecked(String),
}

fn lookup_associate(state: &AppState, trimmed: &str) -> Lookup {
    let key = {
        let Ok(mut credentials) = state.credentials.lock() else {
            return Lookup::Unchecked("The sheet connection could not be read.".into());
        };
        let Ok(Some(spreadsheet_id)) = credentials.spreadsheet_id() else {
            return Lookup::Unchecked(
                "Connect the sheet in Settings before this name can be checked.".into(),
            );
        };
        if spreadsheet_id != TEST_SPREADSHEET_ID {
            return Lookup::Unchecked(Error::WrongSpreadsheet.to_string());
        }
        match credentials.load_key() {
            Ok(key) => key,
            Err(error) => return Lookup::Unchecked(error.to_string()),
        }
    };
    let mut sheet = match GoogleSheet::connect(TEST_SPREADSHEET_ID, key.expose()) {
        Ok(sheet) => sheet,
        Err(error) => return Lookup::Unchecked(error.to_string()),
    };
    drop(key);
    let titles = match sheet.tab_titles() {
        Ok(titles) => titles,
        Err(error) => return Lookup::Unchecked(error.to_string()),
    };
    let Some(template_tab) = titles.first().cloned() else {
        return Lookup::Unchecked("The sheet has no tabs to check.".into());
    };
    let template = match sheet.row_template(&template_tab) {
        Ok(template) => template,
        Err(error) => return Lookup::Unchecked(error.to_string()),
    };
    remember_sheet_choices(state, template.clone());
    let Some(name) = match_dropdown_option(trimmed, &template.associate_options) else {
        return Lookup::Missing;
    };
    let work_date = SystemClock.work_date();
    let has_tab = find_associate_tab(&titles, name, work_date).is_some()
        || find_associate_tab(&titles, name, previous_month(work_date)).is_some();
    if has_tab {
        return Lookup::Matched(name.to_string());
    }
    Lookup::NoTab(format!(
        "No tab for {}. Expected \"{} - {}\".",
        name.trim(),
        name.trim(),
        month_abbrev(work_date)
    ))
}

fn known_choices(from_sheet: Option<Vec<String>>, known: &[&str]) -> Vec<String> {
    let mut options = from_sheet.unwrap_or_default();
    for name in known {
        let present = options
            .iter()
            .any(|option| option.trim().eq_ignore_ascii_case(name));
        if !present {
            options.push((*name).to_string());
        }
    }
    options
}

fn template_for_session(state: &AppState) -> Option<RowTemplate> {
    if let Ok(choices) = state.sheet_choices.lock() {
        if let Some(template) = choices.clone() {
            return Some(template);
        }
    }
    let template = fetch_template(state)?;
    remember_sheet_choices(state, template.clone());
    Some(template)
}

fn fetch_template(state: &AppState) -> Option<RowTemplate> {
    let key = {
        let Ok(mut credentials) = state.credentials.lock() else {
            return None;
        };
        let Ok(Some(spreadsheet_id)) = credentials.spreadsheet_id() else {
            return None;
        };
        if spreadsheet_id != TEST_SPREADSHEET_ID {
            return None;
        }
        credentials.load_key().ok()?
    };
    let mut sheet = GoogleSheet::connect(TEST_SPREADSHEET_ID, key.expose()).ok()?;
    drop(key);
    let titles = sheet.tab_titles().ok()?;
    let work_date = SystemClock.work_date();
    let associate = state.tracker.associate_name().ok().flatten();
    let tab = associate
        .as_deref()
        .and_then(|name| find_associate_tab(&titles, name, work_date))
        .or_else(|| titles.first().map(String::as_str))?;
    sheet.row_template(tab).ok()
}

fn remember_sheet_choices(state: &AppState, template: RowTemplate) {
    if let Ok(mut choices) = state.sheet_choices.lock() {
        *choices = Some(template);
    }
}

fn clear_sheet_choices(state: &AppState) {
    if let Ok(mut choices) = state.sheet_choices.lock() {
        *choices = None;
    }
}

fn connection_snapshot(state: &AppState) -> (Option<String>, Option<String>, bool) {
    let Ok(mut credentials) = state.credentials.lock() else {
        return (None, None, false);
    };
    let email = credentials.service_account_email().ok().flatten();
    let sheet_link = credentials.sheet_link().ok().flatten();
    let key_saved = credentials
        .key_status()
        .ok()
        .is_some_and(|status| status == tracker_core::KeyStatus::Available);
    (email, sheet_link, key_saved)
}

fn field_name(field: Field) -> &'static str {
    match field {
        Field::SubjectLine => "subject_line",
        Field::Platform => "platform",
        Field::Minutes => "minutes",
        Field::TaskType => "task_type",
        Field::Date => "work_date",
    }
}

#[derive(Serialize)]
pub struct HistoryEntryDto {
    entry_id: String,
    subject_line: String,
    platform: String,
    task_type: String,
    minutes: u32,
    notes: String,
    work_date: String,
    sync_status: String,
    pending_delete: bool,
    eod_only: bool,
}

#[derive(Serialize)]
pub struct HistoryDto {
    work_date: String,
    total_minutes: i64,
    entries: Vec<HistoryEntryDto>,
}

#[tauri::command]
pub fn history(state: State<'_, AppState>, work_date: Option<String>) -> Result<HistoryDto, String> {
    let date = match work_date.as_deref().map(str::trim).filter(|value| !value.is_empty()) {
        Some(value) => NaiveDate::parse_from_str(value, "%m-%d-%Y")
            .map_err(|_| "Use a date in MM-DD-YYYY.".to_string())?,
        None => state.tracker.current_work_date(),
    };
    let day = state
        .tracker
        .history_day(date)
        .map_err(|error| error.to_string())?;
    Ok(HistoryDto {
        work_date: format_sheet_date(day.work_date),
        total_minutes: day.total_minutes,
        entries: day
            .entries
            .into_iter()
            .map(|entry| HistoryEntryDto {
                entry_id: entry.entry_id,
                subject_line: entry.subject_line,
                platform: entry.platform.map(|value| value.as_str().to_string()).unwrap_or_default(),
                task_type: entry
                    .task_type
                    .map(|value| value.as_str().to_string())
                    .unwrap_or_default(),
                minutes: entry.minutes,
                notes: entry.notes.unwrap_or_default(),
                work_date: format_sheet_date(entry.work_date),
                sync_status: entry.sync_status.as_str().to_string(),
                        pending_delete: entry.pending_delete,
                        eod_only: entry.eod_only,
                    })
            .collect(),
    })
}

#[derive(serde::Deserialize)]
pub struct EditPayload {
    entry_id: String,
    subject_line: String,
    platform: String,
    minutes: String,
    task_type: String,
    notes: String,
    work_date: String,
    eod_only: bool,
    acknowledge_daily_warning: bool,
}

#[tauri::command]
pub fn save_edit(state: State<'_, AppState>, edit: EditPayload) -> SaveResponse {
    let input = EditInput {
        subject_line: edit.subject_line,
        platform: edit.platform,
        minutes: edit.minutes,
        task_type: edit.task_type,
        notes: edit.notes,
        work_date: edit.work_date,
        eod_only: edit.eod_only,
    };
    match state
        .tracker
        .edit_entry(&edit.entry_id, &input, edit.acknowledge_daily_warning)
    {
        Ok(tracker_core::EditOutcome::Saved(entry)) => SaveResponse::Saved {
            pending: entry.sync_status != SyncStatus::Synced,
        },
        Ok(tracker_core::EditOutcome::NeedsConfirmation(limit)) => {
            SaveResponse::NeedsConfirmation {
                limit: limit_dto(limit),
            }
        }
        Ok(tracker_core::EditOutcome::Blocked(limit)) => SaveResponse::Blocked {
            limit: limit_dto(limit),
        },
        Err(Error::Validation(failure)) => SaveResponse::Invalid {
            errors: failure
                .errors
                .into_iter()
                .map(|error| FieldErrorDto {
                    task_index: error.task_index,
                    field: field_name(error.field),
                    message: error.message,
                })
                .collect(),
        },
        Err(Error::EntryNotPending) => SaveResponse::Failed {
            message: "This entry is waiting to be deleted.".into(),
        },
        Err(error) => SaveResponse::Failed {
            message: error.to_string(),
        },
    }
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DeleteResponse {
    Removed,
    Queued,
    Failed { message: String },
}

#[tauri::command]
pub fn delete_entry(state: State<'_, AppState>, entry_id: String) -> DeleteResponse {
    match state.tracker.delete_entry(&entry_id) {
        Ok(Removal::Removed) => DeleteResponse::Removed,
        Ok(Removal::Queued) => DeleteResponse::Queued,
        Err(error) => DeleteResponse::Failed {
            message: error.to_string(),
        },
    }
}

#[tauri::command]
pub fn retry_entry(state: State<'_, AppState>, entry_id: String) -> Result<(), String> {
    state
        .tracker
        .retry_entry(&entry_id)
        .map_err(|error| error.to_string())
}

#[derive(Serialize)]
pub struct EodDto {
    subject: String,
    body: String,
    notice: Option<String>,
    work_date: String,
}

#[tauri::command]
pub fn end_of_day(state: State<'_, AppState>) -> Result<EodDto, String> {
    let draft = state
        .tracker
        .end_of_day()
        .map_err(|error| error.to_string())?;
    let work_date = format_sheet_date(SystemClock.work_date());
    Ok(EodDto {
        subject: draft.subject,
        body: draft.body,
        notice: draft.notice,
        work_date,
    })
}

#[tauri::command]
pub fn copy_text(app: AppHandle, text: String) -> Result<(), String> {
    app.clipboard()
        .write_text(text)
        .map_err(|_| "The text could not be copied.".to_string())
}
