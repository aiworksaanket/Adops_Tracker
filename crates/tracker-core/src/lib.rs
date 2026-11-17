//! Local-first core for AdOps Work Tracker.
//!
//! Windows and macOS share this crate. The Tauri shell is a later phase.
//! Each task's time is written in the Mins column. Total Min and Total Hr are
//! footer labels, not columns. Sheet writes insert after the last data row,
//! above a `Total Min =` footer label. Date and
//! Completed Date are MM-DD-YYYY and equal. Each associate has their own tab,
//! for example `Sanket - Oct` or `Sanket - Nov 2026`. The Entry ID goes in hidden column L.

#![deny(unsafe_code)]

mod auth;
mod backoff;
mod clipboard;
mod clock;
mod daily_limit;
mod db;
mod eod;
mod error;
mod google_sheets;
mod launch;
mod model;
mod month_tabs;
mod outcome;
mod paths;
mod sheet;
mod sync;
mod tracker;
mod validation;

#[cfg(test)]
mod scenarios;

pub use auth::{
    spreadsheet_id_from_link, system_secret_store, Credentials, KeyStatus, SecretKey, SecretStore,
    SetupGap, SyncReadiness, SystemSecretStore, DEFAULT_SERVICE_ACCOUNT_EMAIL, DEFAULT_SHEET_LINK,
    SHEET_SHARE_INSTRUCTIONS,
};
pub use backoff::delay_for_retry_count;
pub use clipboard::{import_clipboard, parse_clipboard, ParsedClipboard, SubjectImport};
pub use clock::{work_date_for, Clock, FixedClock, SystemClock};
pub use daily_limit::{
    band_for_total, evaluate_daily_limit, DailyLimitOutcome, LimitBand, SavePermission,
    DAILY_TARGET_MINUTES, DAILY_WARNING_MINUTES,
};
pub use db::{Database, PendingWrite};
pub use eod::{eod_subject, render_eod, EodDraft};
pub use error::{is_sheet_quota, Error};
pub use google_sheets::GoogleSheet;
pub use launch::launch_needs_settings;
pub use model::{Entry, Platform, PreEdit, SyncStatus, TaskType, COMPLETED_STATUS};
pub use month_tabs::{
    ensure_work_month_tabs, sync_after_month_tabs, MonthTabCheck, MonthTabGate,
};
pub use outcome::{EditOutcome, SaveOutcome};
pub use paths::AppPaths;
pub use sheet::{
    associate_label, canonical_associate, data_row_above_footer, find_associate_tab,
    find_footer_row, format_sheet_date, insert_index, is_associate_month_tab, is_exact_month_tab,
    match_dropdown_option, month_abbrev, month_clear_plan, month_tab_name, new_month_tab_name,
    previous_month, sheets_date_serial, tracker_dates, MonthClear, RowTemplate, SheetCell,
    TrackerDates, ENTRY_ID_COLUMN, ENTRY_ID_HEADER, MINS_COLUMN_INDEX, MINS_HEADER,
    TEST_SPREADSHEET_ID,
};
pub use sync::{dismiss_retired_footer_notice, flush_pending, prepare_sync, SheetPort, SyncOutcome};
pub use tracker::{App, DaySummary, HistoryDay, Removal, Tracker};
pub use validation::{EditInput, Field, FieldError, TaskInput, ValidationFailure};
