//! Local-first core for AdOps Work Tracker.
//!
//! Windows and macOS share this crate. The Tauri shell is a later phase.
//! Sheet writes insert after the last data row, above a `Total Min =` footer. Date and
//! Completed Date are MM-DD-YYYY and equal. The month tab is `Mon YYYY`,
//! for example `Oct 2026`. The Entry ID goes in hidden column L.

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
    SetupGap, SyncReadiness, SystemSecretStore, SHEET_SHARE_INSTRUCTIONS,
};
pub use backoff::delay_for_retry_count;
pub use clipboard::{parse_clipboard, ParsedClipboard};
pub use clock::{work_date_for, Clock, FixedClock, SystemClock};
pub use daily_limit::{
    band_for_total, evaluate_daily_limit, DailyLimitOutcome, LimitBand, SavePermission,
    DAILY_TARGET_MINUTES, DAILY_WARNING_MINUTES,
};
pub use db::{Database, PendingWrite};
pub use eod::{eod_subject, render_eod, EodDraft};
pub use error::Error;
pub use google_sheets::GoogleSheet;
pub use launch::launch_needs_settings;
pub use model::{Entry, Platform, PreEdit, SyncStatus, TaskType, COMPLETED_STATUS};
pub use outcome::{EditOutcome, SaveOutcome};
pub use paths::AppPaths;
pub use sheet::{
    canonical_associate, data_row_above_footer, find_footer_row, format_sheet_date, insert_index,
    is_exact_month_tab, month_tab_name, tracker_dates, TrackerDates, ENTRY_ID_COLUMN,
    ENTRY_ID_HEADER, TEST_SPREADSHEET_ID,
};
pub use sync::{flush_pending, SheetPort, SyncOutcome};
pub use tracker::{App, DaySummary, HistoryDay, Removal, Tracker};
pub use validation::{EditInput, Field, FieldError, TaskInput, ValidationFailure};
