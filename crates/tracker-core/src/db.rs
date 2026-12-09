use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use chrono::{DateTime, NaiveDate, SecondsFormat, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use uuid::Uuid;

use crate::backoff::delay_for_retry_count;
use crate::daily_limit::evaluate_daily_limit;
use crate::error::Error;
use crate::model::{Entry, Platform, PreEdit, SyncStatus, TaskType, COMPLETED_STATUS};
use crate::outcome::{EditOutcome, SaveOutcome};
use crate::validation::{ValidEdit, ValidTask};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS settings (
    key TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS save_sequence (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    next_order INTEGER NOT NULL
);

INSERT OR IGNORE INTO save_sequence (id, next_order) VALUES (1, 1);

CREATE TABLE IF NOT EXISTS entries (
    entry_id TEXT PRIMARY KEY NOT NULL,
    save_order INTEGER NOT NULL UNIQUE,
    saved_at TEXT NOT NULL,
    work_date TEXT NOT NULL,
    subject_line TEXT NOT NULL,
    status TEXT NOT NULL,
    associate TEXT NOT NULL,
    platform TEXT NOT NULL,
    minutes INTEGER NOT NULL CHECK (minutes >= 0 AND (eod_only = 1 OR minutes > 0)),
    task_type TEXT NOT NULL,
    notes TEXT,
    sheet_row_number INTEGER,
    sync_status TEXT NOT NULL CHECK (sync_status IN ('queued', 'synced', 'needs_review')),
    next_retry_at TEXT,
    retry_count INTEGER NOT NULL DEFAULT 0 CHECK (retry_count >= 0),
    has_pending_edit INTEGER NOT NULL DEFAULT 0 CHECK (has_pending_edit IN (0, 1)),
    pre_edit_subject_line TEXT,
    pre_edit_platform TEXT,
    pre_edit_task_type TEXT,
    pre_edit_minutes INTEGER,
    pending_delete INTEGER NOT NULL DEFAULT 0 CHECK (pending_delete IN (0, 1)),
    eod_only INTEGER NOT NULL DEFAULT 0 CHECK (eod_only IN (0, 1))
);

CREATE INDEX IF NOT EXISTS idx_entries_day ON entries (associate, work_date, save_order);
CREATE INDEX IF NOT EXISTS idx_entries_sync ON entries (sync_status, save_order);
";

const ENTRY_COLUMNS: &str = "
    entry_id, save_order, saved_at, work_date, subject_line, status, associate,
    platform, minutes, task_type, notes, sheet_row_number, sync_status,
    next_retry_at, retry_count, has_pending_edit,
    pre_edit_subject_line, pre_edit_platform, pre_edit_task_type, pre_edit_minutes,
    pending_delete, eod_only
";

const SETTING_ASSOCIATE: &str = "associate_name";
const SETTING_EMAIL: &str = "service_account_email";
const SETTING_SHEET: &str = "sheet_link";
const SETTING_NOTICE: &str = "sync_notice";
const ASSOCIATE_MATCH: &str = "lower(trim(associate)) = lower(trim(?1))";

#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingWrite {
    /// Not confirmed in the sheet. The caller checks the Entry ID before appending.
    Create(Entry),
    /// A known row has a local edit. The caller verifies that row before updating.
    Update(Entry),
}

struct EntryRow {
    entry_id: String,
    save_order: i64,
    saved_at: String,
    work_date: String,
    subject_line: String,
    status: String,
    associate: String,
    platform: String,
    minutes: i64,
    task_type: String,
    notes: Option<String>,
    sheet_row_number: Option<i64>,
    sync_status: String,
    next_retry_at: Option<String>,
    retry_count: i64,
    has_pending_edit: i64,
    pre_edit_subject_line: Option<String>,
    pre_edit_platform: Option<String>,
    pre_edit_task_type: Option<String>,
    pre_edit_minutes: Option<i64>,
    pending_delete: i64,
    eod_only: i64,
}

impl Database {
    pub fn open(path: &Path) -> Result<Self, Error> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        migrate(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    pub fn open_in_memory() -> Result<Self, Error> {
        let conn = Connection::open_in_memory()?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        migrate(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    pub fn set_associate_name(&self, name: &str) -> Result<(), Error> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(Error::MissingAssociate);
        }
        self.set_setting(SETTING_ASSOCIATE, trimmed)
    }

    pub fn associate_name(&self) -> Result<Option<String>, Error> {
        self.get_setting(SETTING_ASSOCIATE)
    }

    /// Blank and whitespace-only names are not configured.
    /// Stored names are trimmed. Totals still match older rows with surrounding spaces.
    pub fn configured_associate(&self) -> Result<Option<String>, Error> {
        Ok(self
            .associate_name()?
            .filter(|name| !name.trim().is_empty()))
    }

    pub fn set_service_account_email(&self, email: &str) -> Result<(), Error> {
        self.set_setting(SETTING_EMAIL, email)
    }

    pub fn service_account_email(&self) -> Result<Option<String>, Error> {
        self.get_setting(SETTING_EMAIL)
    }

    pub fn set_sheet_link(&self, link: &str) -> Result<(), Error> {
        self.set_setting(SETTING_SHEET, link)
    }

    pub fn set_connection(&self, email: &str, sheet_link: &str) -> Result<(), Error> {
        self.with_tx(|tx| {
            write_setting(tx, SETTING_EMAIL, email)?;
            write_setting(tx, SETTING_SHEET, sheet_link)?;
            Ok(())
        })
    }

    #[cfg(test)]
    pub(crate) fn requeue_for_test(&self, entry_id: &str) -> Result<(), Error> {
        self.with_conn(|conn| {
            conn.execute(
                "UPDATE entries SET sync_status = 'queued', next_retry_at = NULL WHERE entry_id = ?1",
                params![entry_id],
            )?;
            Ok(())
        })
    }

    #[cfg(test)]
    pub(crate) fn insert_for_test(
        &self,
        associate: &str,
        work_date: NaiveDate,
        saved_at: DateTime<Utc>,
        task: &ValidTask,
    ) -> Result<Entry, Error> {
        self.with_tx(|tx| insert_entry(tx, associate, work_date, saved_at, task))
    }

    pub fn sheet_link(&self) -> Result<Option<String>, Error> {
        self.get_setting(SETTING_SHEET)
    }

    pub fn setting_keys(&self) -> Result<Vec<String>, Error> {
        self.with_conn(|conn| {
            let mut statement = conn.prepare("SELECT key FROM settings ORDER BY key")?;
            let keys = statement
                .query_map([], |row| row.get(0))?
                .collect::<Result<Vec<String>, _>>()?;
            Ok(keys)
        })
    }

    pub(crate) fn save_new_entries(
        &self,
        associate: &str,
        work_date: NaiveDate,
        saved_at: DateTime<Utc>,
        tasks: &[ValidTask],
        acknowledge_daily_warning: bool,
    ) -> Result<SaveOutcome, Error> {
        if tasks.is_empty() {
            return Err(Error::NothingToSave);
        }
        self.with_tx(|tx| {
            let current = sum_minutes(tx, associate, work_date)?;
            let new_minutes: i64 = tasks
                .iter()
                .map(|task| {
                    if task.eod_only {
                        0
                    } else {
                        i64::from(task.minutes)
                    }
                })
                .sum();
            let projected = current + new_minutes;
            let limit = evaluate_daily_limit(current, new_minutes, projected);
            match limit.permission {
                crate::daily_limit::SavePermission::Block => {
                    return Ok(SaveOutcome::Blocked(limit));
                }
                crate::daily_limit::SavePermission::Warn if !acknowledge_daily_warning => {
                    return Ok(SaveOutcome::NeedsConfirmation(limit));
                }
                crate::daily_limit::SavePermission::Allow
                | crate::daily_limit::SavePermission::Warn => {}
            }
            let mut saved = Vec::with_capacity(tasks.len());
            for task in tasks {
                saved.push(insert_entry(tx, associate, work_date, saved_at, task)?);
            }
            Ok(SaveOutcome::Saved(saved))
        })
    }

    pub(crate) fn apply_edit(
        &self,
        entry_id: &str,
        edit: &ValidEdit,
        acknowledge_daily_warning: bool,
    ) -> Result<EditOutcome, Error> {
        self.with_tx(|tx| {
            let entry = load_entry(tx, entry_id)?.ok_or(Error::EntryNotFound)?;
            if entry.pending_delete {
                return Err(Error::EntryNotPending);
            }
            let same_day = edit.work_date == entry.work_date;
            let counted = if entry.eod_only {
                0
            } else {
                i64::from(entry.minutes)
            };
            let next = if edit.eod_only {
                0
            } else {
                i64::from(edit.minutes)
            };
            if !same_day || counted != next {
                let current = sum_minutes(tx, &entry.associate, edit.work_date)?;
                let projected = if same_day {
                    current - counted + next
                } else {
                    current + next
                };
                let limit = evaluate_daily_limit(current, next, projected);
                match limit.permission {
                    crate::daily_limit::SavePermission::Block => {
                        return Ok(EditOutcome::Blocked(limit));
                    }
                    crate::daily_limit::SavePermission::Warn if !acknowledge_daily_warning => {
                        return Ok(EditOutcome::NeedsConfirmation(limit));
                    }
                    crate::daily_limit::SavePermission::Allow
                    | crate::daily_limit::SavePermission::Warn => {}
                }
            }
            write_edit(tx, &entry, edit)?;
            let updated = load_entry(tx, entry_id)?.ok_or(Error::CorruptDatabase)?;
            Ok(EditOutcome::Saved(updated))
        })
    }

    pub fn daily_total_minutes(&self, associate: &str, work_date: NaiveDate) -> Result<i64, Error> {
        self.with_conn(|conn| sum_minutes(conn, associate, work_date))
    }

    pub fn entries_on_date(
        &self,
        associate: &str,
        work_date: NaiveDate,
    ) -> Result<Vec<Entry>, Error> {
        self.with_conn(|conn| {
            let sql = format!(
                "SELECT {ENTRY_COLUMNS} FROM entries
                 WHERE {ASSOCIATE_MATCH} AND work_date = ?2
                 ORDER BY saved_at ASC, save_order ASC"
            );
            let mut statement = conn.prepare(&sql)?;
            let rows = statement.query_map(params![associate, work_date.to_string()], read_row)?;
            rows.map(|row| row.map_err(Error::from).and_then(entry_from_row))
                .collect()
        })
    }

    pub fn get_entry(&self, entry_id: &str) -> Result<Option<Entry>, Error> {
        self.with_conn(|conn| load_entry(conn, entry_id))
    }

    /// Every local entry for this associate, newest work day first.
    pub fn entries_for_associate(&self, associate: &str) -> Result<Vec<Entry>, Error> {
        self.with_conn(|conn| {
            let sql = format!(
                "SELECT {ENTRY_COLUMNS} FROM entries
                 WHERE {ASSOCIATE_MATCH}
                 ORDER BY work_date DESC, saved_at ASC, save_order ASC"
            );
            let mut statement = conn.prepare(&sql)?;
            let rows = statement.query_map(params![associate], read_row)?;
            rows.map(|row| row.map_err(Error::from).and_then(entry_from_row))
                .collect()
        })
    }

    /// Remove an entry that has never been written to the sheet.
    pub fn delete_local_entry(&self, entry_id: &str) -> Result<(), Error> {
        self.with_tx(|tx| {
            let changed = tx.execute(
                "DELETE FROM entries WHERE entry_id = ?1 AND sheet_row_number IS NULL",
                params![entry_id],
            )?;
            if changed == 0 {
                return Err(Error::EntryNotFound);
            }
            Ok(())
        })
    }

    /// Ask sync to delete the sheet row after the Entry ID check.
    pub fn queue_sheet_delete(&self, entry_id: &str) -> Result<(), Error> {
        self.with_tx(|tx| {
            let changed = tx.execute(
                "UPDATE entries SET
                    pending_delete = 1,
                    sync_status = 'queued',
                    next_retry_at = NULL
                 WHERE entry_id = ?1 AND sheet_row_number IS NOT NULL",
                params![entry_id],
            )?;
            if changed == 0 {
                return Err(Error::EntryNotFound);
            }
            Ok(())
        })
    }

    pub fn retry_needs_review(&self, entry_id: &str) -> Result<(), Error> {
        self.with_tx(|tx| {
            let changed = tx.execute(
                "UPDATE entries SET sync_status = 'queued', next_retry_at = NULL
                 WHERE entry_id = ?1 AND sync_status = 'needs_review'",
                params![entry_id],
            )?;
            if changed == 0 {
                let exists = load_entry(tx, entry_id)?.is_some();
                return Err(if exists {
                    Error::EntryNotPending
                } else {
                    Error::EntryNotFound
                });
            }
            Ok(())
        })
    }

    pub fn clear_sheet_row(&self, entry_id: &str) -> Result<(), Error> {
        self.with_tx(|tx| {
            let changed = tx.execute(
                "UPDATE entries SET sheet_row_number = NULL WHERE entry_id = ?1",
                params![entry_id],
            )?;
            if changed == 0 {
                return Err(Error::EntryNotFound);
            }
            Ok(())
        })
    }

    pub fn delete_entry_row(&self, entry_id: &str) -> Result<(), Error> {
        self.with_tx(|tx| {
            let changed =
                tx.execute("DELETE FROM entries WHERE entry_id = ?1", params![entry_id])?;
            if changed == 0 {
                return Err(Error::EntryNotFound);
            }
            Ok(())
        })
    }

    /// Queued work whose retry time has arrived, in original save order.
    /// Needs-review entries are left out so a refused edit is not retried blindly.
    pub fn pending_writes(&self, now: DateTime<Utc>) -> Result<Vec<PendingWrite>, Error> {
        self.with_conn(|conn| {
            let sql = format!(
                "SELECT {ENTRY_COLUMNS} FROM entries
                 WHERE sync_status = 'queued'
                   AND (next_retry_at IS NULL OR next_retry_at <= ?1)
                   AND (eod_only = 0 OR pending_delete = 1)
                 ORDER BY save_order ASC"
            );
            let mut statement = conn.prepare(&sql)?;
            let rows = statement.query_map(params![format_utc(now)], read_row)?;
            rows.map(|row| {
                let entry = entry_from_row(row?)?;
                Ok(match entry.sheet_row_number {
                    Some(_) => PendingWrite::Update(entry),
                    None => PendingWrite::Create(entry),
                })
            })
            .collect()
        })
    }

    pub fn count_entries_for_associate(&self, name: &str) -> Result<i64, Error> {
        self.with_conn(|conn| {
            conn.query_row(
                &format!("SELECT COUNT(*) FROM entries WHERE {ASSOCIATE_MATCH}"),
                params![name],
                |row| row.get(0),
            )
            .map_err(Error::from)
        })
    }

    /// Point every local row for `from` at `to`.
    ///
    /// Rows already written to the sheet are queued for the edit path.
    /// Rows that have not been written keep their queued create.
    pub fn rename_associate(&self, from: &str, to: &str) -> Result<usize, Error> {
        let to = to.trim();
        if to.is_empty() {
            return Err(Error::MissingAssociate);
        }
        self.with_tx(|tx| {
            let local_only = tx.execute(
                "UPDATE entries SET associate = ?1
                 WHERE lower(trim(associate)) = lower(trim(?2)) AND sheet_row_number IS NULL",
                params![to, from],
            )?;
            let queued_edits = tx.execute(
                "UPDATE entries SET
                    associate = ?1,
                    sync_status = 'queued',
                    next_retry_at = NULL,
                    has_pending_edit = 1,
                    pre_edit_subject_line = COALESCE(pre_edit_subject_line, subject_line),
                    pre_edit_platform = COALESCE(pre_edit_platform, platform),
                    pre_edit_task_type = COALESCE(pre_edit_task_type, task_type),
                    pre_edit_minutes = COALESCE(pre_edit_minutes, minutes)
                 WHERE lower(trim(associate)) = lower(trim(?2)) AND sheet_row_number IS NOT NULL",
                params![to, from],
            )?;
            Ok(local_only + queued_edits)
        })
    }

    pub fn needs_review_count(&self) -> Result<i64, Error> {
        self.with_conn(|conn| {
            conn.query_row(
                "SELECT COUNT(*) FROM entries WHERE sync_status = 'needs_review'",
                [],
                |row| row.get(0),
            )
            .map_err(Error::from)
        })
    }

    /// Drop a sheet job for an EOD-only row. A sheet delete that is already queued stays.
    pub fn park_eod_only_jobs(&self) -> Result<bool, Error> {
        self.with_conn(|conn| {
            let changed = conn.execute(
                "UPDATE entries SET
                    sync_status = 'synced',
                    next_retry_at = NULL,
                    retry_count = 0,
                    has_pending_edit = 0,
                    pre_edit_subject_line = NULL,
                    pre_edit_platform = NULL,
                    pre_edit_task_type = NULL,
                    pre_edit_minutes = NULL
                 WHERE eod_only = 1 AND pending_delete = 0 AND sync_status != 'synced'",
                [],
            )?;
            Ok(changed > 0)
        })
    }

    #[cfg(test)]
    pub fn mark_queued_for_test(&self, entry_id: &str) -> Result<(), Error> {
        self.with_conn(|conn| {
            conn.execute(
                "UPDATE entries SET sync_status = 'queued', next_retry_at = NULL WHERE entry_id = ?1",
                params![entry_id],
            )?;
            Ok(())
        })
    }

    /// An EOD-only row is finished locally. It has no sheet row and no queue job.
    pub fn settle_local(&self, entry_id: &str) -> Result<(), Error> {
        self.with_tx(|tx| {
            let changed = tx.execute(
                "UPDATE entries SET
                    sync_status = 'synced',
                    sheet_row_number = NULL,
                    pending_delete = 0,
                    next_retry_at = NULL,
                    retry_count = 0,
                    has_pending_edit = 0,
                    pre_edit_subject_line = NULL,
                    pre_edit_platform = NULL,
                    pre_edit_task_type = NULL,
                    pre_edit_minutes = NULL,
                    eod_only = 1
                 WHERE entry_id = ?1",
                params![entry_id],
            )?;
            if changed == 0 {
                return Err(Error::EntryNotFound);
            }
            Ok(())
        })
    }

    /// A delete already recorded that the Entry ID is gone. Finish it without another sheet call.
    pub fn finish_missing_delete(&self, subject: &str) -> Result<bool, Error> {
        self.with_tx(|tx| {
            let kept = tx.execute(
                "UPDATE entries SET
                    sync_status = 'synced',
                    sheet_row_number = NULL,
                    pending_delete = 0,
                    next_retry_at = NULL,
                    retry_count = 0,
                    has_pending_edit = 0,
                    pre_edit_subject_line = NULL,
                    pre_edit_platform = NULL,
                    pre_edit_task_type = NULL,
                    pre_edit_minutes = NULL
                 WHERE eod_only = 1
                   AND pending_delete = 1
                   AND sync_status = 'needs_review'
                   AND subject_line = ?1",
                params![subject],
            )?;
            let removed = tx.execute(
                "DELETE FROM entries
                 WHERE eod_only = 0
                   AND pending_delete = 1
                   AND sync_status = 'needs_review'
                   AND subject_line = ?1",
                params![subject],
            )?;
            Ok(kept + removed > 0)
        })
    }

    pub fn queued_count(&self) -> Result<i64, Error> {
        self.with_conn(|conn| {
            conn.query_row(
                "SELECT COUNT(*) FROM entries WHERE sync_status = 'queued'",
                [],
                |row| row.get(0),
            )
            .map_err(Error::from)
        })
    }

    pub fn set_sync_notice(&self, notice: Option<&str>) -> Result<(), Error> {
        match notice.map(str::trim).filter(|text| !text.is_empty()) {
            Some(text) => self.set_setting(SETTING_NOTICE, text),
            None => self.with_conn(|conn| {
                conn.execute(
                    "DELETE FROM settings WHERE key = ?1",
                    params![SETTING_NOTICE],
                )?;
                Ok(())
            }),
        }
    }

    pub fn sync_notice(&self) -> Result<Option<String>, Error> {
        self.get_setting(SETTING_NOTICE)
    }

    /// Queued rows become due immediately. Used when a retired alert had delayed them.
    pub fn release_queued_retries(&self) -> Result<(), Error> {
        self.with_conn(|conn| {
            conn.execute(
                "UPDATE entries SET next_retry_at = NULL WHERE sync_status = 'queued'",
                [],
            )?;
            Ok(())
        })
    }

    pub fn mark_synced(&self, entry_id: &str, sheet_row: i64) -> Result<(), Error> {
        if sheet_row <= 0 {
            return Err(Error::InvalidSheetRow);
        }
        self.with_tx(|tx| {
            let changed = tx.execute(
                "UPDATE entries SET
                    sync_status = 'synced',
                    sheet_row_number = ?2,
                    next_retry_at = NULL,
                    retry_count = 0,
                    has_pending_edit = 0,
                    pre_edit_subject_line = NULL,
                    pre_edit_platform = NULL,
                    pre_edit_task_type = NULL,
                    pre_edit_minutes = NULL
                 WHERE entry_id = ?1",
                params![entry_id, sheet_row],
            )?;
            if changed == 0 {
                return Err(Error::EntryNotFound);
            }
            Ok(())
        })
    }

    pub fn mark_needs_review(&self, entry_id: &str) -> Result<(), Error> {
        self.with_tx(|tx| {
            let changed = tx.execute(
                "UPDATE entries SET sync_status = 'needs_review', next_retry_at = NULL
                 WHERE entry_id = ?1",
                params![entry_id],
            )?;
            if changed == 0 {
                return Err(Error::EntryNotFound);
            }
            Ok(())
        })
    }

    /// Hold a queued row so a second sync cannot write it at the same time.
    ///
    /// The sheet insert is not inside this database, so two open copies can both
    /// see the row as queued and append it twice. The first claim wins. The hold
    /// expires so a crash still retries.
    pub(crate) fn claim_for_sync(&self, entry_id: &str, now: DateTime<Utc>) -> Result<bool, Error> {
        let until = now + chrono::Duration::seconds(120);
        self.with_conn(|conn| {
            let changed = conn.execute(
                "UPDATE entries SET next_retry_at = ?2
                 WHERE entry_id = ?1
                   AND sync_status = 'queued'
                   AND (next_retry_at IS NULL OR next_retry_at <= ?3)",
                params![entry_id, format_utc(until), format_utc(now)],
            )?;
            Ok(changed == 1)
        })
    }

    /// Keep the entry, and schedule the next attempt. Failures never delete it.
    pub fn record_sync_failure(&self, entry_id: &str, now: DateTime<Utc>) -> Result<(), Error> {
        self.with_tx(|tx| {
            let row: Option<(String, i64)> = tx
                .query_row(
                    "SELECT sync_status, retry_count FROM entries WHERE entry_id = ?1",
                    params![entry_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((status, retry_count)) = row else {
                return Err(Error::EntryNotFound);
            };
            if status != SyncStatus::Queued.as_str() {
                return Err(Error::EntryNotPending);
            }
            let next_count = retry_count + 1;
            let next_at =
                now + delay_for_retry_count(u32::try_from(next_count).unwrap_or(u32::MAX));
            tx.execute(
                "UPDATE entries SET retry_count = ?2, next_retry_at = ?3 WHERE entry_id = ?1",
                params![entry_id, next_count, format_utc(next_at)],
            )?;
            Ok(())
        })
    }

    fn set_setting(&self, key: &str, value: &str) -> Result<(), Error> {
        self.with_conn(|conn| write_setting(conn, key, value))
    }

    fn get_setting(&self, key: &str) -> Result<Option<String>, Error> {
        self.with_conn(|conn| {
            let value = conn
                .query_row(
                    "SELECT value FROM settings WHERE key = ?1",
                    params![key],
                    |row| row.get(0),
                )
                .optional()?;
            Ok(value)
        })
    }

    fn with_conn<T>(&self, f: impl FnOnce(&Connection) -> Result<T, Error>) -> Result<T, Error> {
        let conn = self.lock()?;
        f(&conn)
    }

    fn with_tx<T>(
        &self,
        f: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        let value = f(&tx)?;
        tx.commit()?;
        Ok(value)
    }

    fn lock(&self) -> Result<MutexGuard<'_, Connection>, Error> {
        match self.conn.lock() {
            Ok(guard) => Ok(guard),
            // A panic in one request must not make the saved account look deleted.
            Err(poisoned) => Ok(poisoned.into_inner()),
        }
    }
}

fn optional_platform(value: &str, eod_only: bool) -> Result<Option<Platform>, Error> {
    if value.trim().is_empty() {
        if eod_only {
            Ok(None)
        } else {
            Err(Error::CorruptDatabase)
        }
    } else {
        Platform::parse(value)
            .map(Some)
            .ok_or(Error::CorruptDatabase)
    }
}

fn optional_task_type(value: &str, eod_only: bool) -> Result<Option<TaskType>, Error> {
    if value.trim().is_empty() {
        if eod_only {
            Ok(None)
        } else {
            Err(Error::CorruptDatabase)
        }
    } else {
        TaskType::parse(value)
            .map(Some)
            .ok_or(Error::CorruptDatabase)
    }
}

fn write_setting(conn: &Connection, key: &str, value: &str) -> Result<(), Error> {
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

fn migrate(conn: &Connection) -> Result<(), Error> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version == 0 {
        conn.execute_batch(SCHEMA)?;
        conn.pragma_update(None, "user_version", 4)?;
        Ok(())
    } else if version == 1 {
        conn.execute(
            "ALTER TABLE entries ADD COLUMN pending_delete INTEGER NOT NULL DEFAULT 0 CHECK (pending_delete IN (0, 1))",
            [],
        )?;
        add_eod_only(conn)?;
        allow_blank_eod_details(conn)?;
        Ok(())
    } else if version == 2 {
        add_eod_only(conn)?;
        allow_blank_eod_details(conn)?;
        Ok(())
    } else if version == 3 {
        allow_blank_eod_details(conn)?;
        Ok(())
    } else if version == 4 {
        Ok(())
    } else {
        Err(Error::UnsupportedDatabaseVersion(version))
    }
}

fn allow_blank_eod_details(conn: &Connection) -> Result<(), Error> {
    conn.execute_batch(
        "CREATE TABLE entries_v4 (
            entry_id TEXT PRIMARY KEY NOT NULL,
            save_order INTEGER NOT NULL UNIQUE,
            saved_at TEXT NOT NULL,
            work_date TEXT NOT NULL,
            subject_line TEXT NOT NULL,
            status TEXT NOT NULL,
            associate TEXT NOT NULL,
            platform TEXT NOT NULL,
            minutes INTEGER NOT NULL CHECK (minutes >= 0 AND (eod_only = 1 OR minutes > 0)),
            task_type TEXT NOT NULL,
            notes TEXT,
            sheet_row_number INTEGER,
            sync_status TEXT NOT NULL CHECK (sync_status IN ('queued', 'synced', 'needs_review')),
            next_retry_at TEXT,
            retry_count INTEGER NOT NULL DEFAULT 0 CHECK (retry_count >= 0),
            has_pending_edit INTEGER NOT NULL DEFAULT 0 CHECK (has_pending_edit IN (0, 1)),
            pre_edit_subject_line TEXT,
            pre_edit_platform TEXT,
            pre_edit_task_type TEXT,
            pre_edit_minutes INTEGER,
            pending_delete INTEGER NOT NULL DEFAULT 0 CHECK (pending_delete IN (0, 1)),
            eod_only INTEGER NOT NULL DEFAULT 0 CHECK (eod_only IN (0, 1))
        );
        INSERT INTO entries_v4 (
            entry_id, save_order, saved_at, work_date, subject_line, status, associate,
            platform, minutes, task_type, notes, sheet_row_number, sync_status,
            next_retry_at, retry_count, has_pending_edit,
            pre_edit_subject_line, pre_edit_platform, pre_edit_task_type, pre_edit_minutes,
            pending_delete, eod_only
        )
        SELECT
            entry_id, save_order, saved_at, work_date, subject_line, status, associate,
            platform, minutes, task_type, notes, sheet_row_number, sync_status,
            next_retry_at, retry_count, has_pending_edit,
            pre_edit_subject_line, pre_edit_platform, pre_edit_task_type, pre_edit_minutes,
            pending_delete, eod_only
        FROM entries;
        DROP TABLE entries;
        ALTER TABLE entries_v4 RENAME TO entries;
        CREATE INDEX IF NOT EXISTS idx_entries_day ON entries (associate, work_date, save_order);
        CREATE INDEX IF NOT EXISTS idx_entries_sync ON entries (sync_status, save_order);",
    )?;
    conn.pragma_update(None, "user_version", 4)?;
    Ok(())
}

fn add_eod_only(conn: &Connection) -> Result<(), Error> {
    conn.execute(
        "ALTER TABLE entries ADD COLUMN eod_only INTEGER NOT NULL DEFAULT 0 CHECK (eod_only IN (0, 1))",
        [],
    )?;
    conn.pragma_update(None, "user_version", 3)?;
    Ok(())
}

fn sum_minutes(conn: &Connection, associate: &str, work_date: NaiveDate) -> Result<i64, Error> {
    let total = conn.query_row(
        &format!(
            "SELECT COALESCE(SUM(minutes), 0) FROM entries WHERE {ASSOCIATE_MATCH} AND work_date = ?2 AND eod_only = 0"
        ),
        params![associate, work_date.to_string()],
        |row| row.get(0),
    )?;
    Ok(total)
}

fn insert_entry(
    conn: &Connection,
    associate: &str,
    work_date: NaiveDate,
    saved_at: DateTime<Utc>,
    task: &ValidTask,
) -> Result<Entry, Error> {
    let save_order: i64 = conn.query_row(
        "SELECT next_order FROM save_sequence WHERE id = 1",
        [],
        |row| row.get(0),
    )?;
    conn.execute(
        "UPDATE save_sequence SET next_order = next_order + 1 WHERE id = 1",
        [],
    )?;
    let entry_id = Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO entries (
            entry_id, save_order, saved_at, work_date, subject_line, status, associate,
            platform, minutes, task_type, notes, sheet_row_number, sync_status,
            next_retry_at, retry_count, has_pending_edit,
            pre_edit_subject_line, pre_edit_platform, pre_edit_task_type, pre_edit_minutes,
            eod_only
         ) VALUES (
            ?1, ?2, ?3, ?4, ?5, ?6, ?7,
            ?8, ?9, ?10, ?11, NULL, ?12,
            NULL, 0, 0,
            NULL, NULL, NULL, NULL,
            ?13
         )",
        params![
            entry_id,
            save_order,
            format_utc(saved_at),
            work_date.to_string(),
            task.subject_line,
            COMPLETED_STATUS,
            associate,
            platform_name(task.platform),
            task.minutes,
            task_type_name(task.task_type),
            task.notes,
            if task.eod_only { "synced" } else { "queued" },
            i64::from(task.eod_only),
        ],
    )?;
    load_entry(conn, &entry_id)?.ok_or(Error::CorruptDatabase)
}

fn write_edit(conn: &Connection, entry: &Entry, edit: &ValidEdit) -> Result<(), Error> {
    let staying_local = edit.eod_only && (entry.eod_only || entry.sheet_row_number.is_none());
    if staying_local {
        conn.execute(
            "UPDATE entries SET
                subject_line = ?1,
                platform = ?2,
                minutes = ?3,
                task_type = ?4,
                notes = ?5,
                work_date = ?6,
                eod_only = 1,
                pending_delete = 0,
                sheet_row_number = NULL,
                sync_status = 'synced',
                next_retry_at = NULL,
                has_pending_edit = 0,
                pre_edit_subject_line = NULL,
                pre_edit_platform = NULL,
                pre_edit_task_type = NULL,
                pre_edit_minutes = NULL
             WHERE entry_id = ?7",
            params![
                edit.subject_line,
                platform_name(edit.platform),
                edit.minutes,
                task_type_name(edit.task_type),
                edit.notes,
                edit.work_date.to_string(),
                entry.entry_id,
            ],
        )?;
        return Ok(());
    }
    if edit.eod_only {
        conn.execute(
            "UPDATE entries SET
                subject_line = ?1,
                platform = ?2,
                minutes = ?3,
                task_type = ?4,
                notes = ?5,
                work_date = ?6,
                eod_only = 1,
                pending_delete = 1,
                sync_status = 'queued',
                next_retry_at = NULL,
                has_pending_edit = 0,
                pre_edit_subject_line = NULL,
                pre_edit_platform = NULL,
                pre_edit_task_type = NULL,
                pre_edit_minutes = NULL
             WHERE entry_id = ?7",
            params![
                edit.subject_line,
                platform_name(edit.platform),
                edit.minutes,
                task_type_name(edit.task_type),
                edit.notes,
                edit.work_date.to_string(),
                entry.entry_id,
            ],
        )?;
        return Ok(());
    }
    if entry.eod_only {
        conn.execute(
            "UPDATE entries SET
                subject_line = ?1,
                platform = ?2,
                minutes = ?3,
                task_type = ?4,
                notes = ?5,
                work_date = ?6,
                eod_only = 0,
                pending_delete = 0,
                sheet_row_number = NULL,
                sync_status = 'queued',
                next_retry_at = NULL,
                has_pending_edit = 0,
                pre_edit_subject_line = NULL,
                pre_edit_platform = NULL,
                pre_edit_task_type = NULL,
                pre_edit_minutes = NULL
             WHERE entry_id = ?7",
            params![
                edit.subject_line,
                platform_name(edit.platform),
                edit.minutes,
                task_type_name(edit.task_type),
                edit.notes,
                edit.work_date.to_string(),
                entry.entry_id,
            ],
        )?;
        return Ok(());
    }
    if entry.sheet_row_number.is_none() {
        conn.execute(
            "UPDATE entries SET
                subject_line = ?1,
                platform = ?2,
                minutes = ?3,
                task_type = ?4,
                notes = ?5,
                work_date = ?6,
                has_pending_edit = 0,
                pre_edit_subject_line = NULL,
                pre_edit_platform = NULL,
                pre_edit_task_type = NULL,
                pre_edit_minutes = NULL,
                sync_status = 'queued',
                next_retry_at = NULL
             WHERE entry_id = ?7",
            params![
                edit.subject_line,
                platform_name(edit.platform),
                edit.minutes,
                task_type_name(edit.task_type),
                edit.notes,
                edit.work_date.to_string(),
                entry.entry_id,
            ],
        )?;
        return Ok(());
    }

    if entry.pre_edit.is_some() {
        conn.execute(
            "UPDATE entries SET
                subject_line = ?1,
                platform = ?2,
                minutes = ?3,
                task_type = ?4,
                notes = ?5,
                work_date = ?6,
                has_pending_edit = 1,
                sync_status = 'queued',
                next_retry_at = NULL,
                retry_count = 0
             WHERE entry_id = ?7",
            params![
                edit.subject_line,
                platform_name(edit.platform),
                edit.minutes,
                task_type_name(edit.task_type),
                edit.notes,
                edit.work_date.to_string(),
                entry.entry_id,
            ],
        )?;
        return Ok(());
    }

    conn.execute(
        "UPDATE entries SET
            pre_edit_subject_line = subject_line,
            pre_edit_platform = platform,
            pre_edit_task_type = task_type,
            pre_edit_minutes = minutes,
            subject_line = ?1,
            platform = ?2,
            minutes = ?3,
            task_type = ?4,
            notes = ?5,
            work_date = ?6,
            has_pending_edit = 1,
            sync_status = 'queued',
            next_retry_at = NULL,
            retry_count = 0
         WHERE entry_id = ?7",
        params![
            edit.subject_line,
            platform_name(edit.platform),
            edit.minutes,
            task_type_name(edit.task_type),
            edit.notes,
            edit.work_date.to_string(),
            entry.entry_id,
        ],
    )?;
    Ok(())
}

fn load_entry(conn: &Connection, entry_id: &str) -> Result<Option<Entry>, Error> {
    let sql = format!("SELECT {ENTRY_COLUMNS} FROM entries WHERE entry_id = ?1");
    let row = conn
        .query_row(&sql, params![entry_id], read_row)
        .optional()?;
    row.map(entry_from_row).transpose()
}

fn read_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<EntryRow> {
    Ok(EntryRow {
        entry_id: row.get(0)?,
        save_order: row.get(1)?,
        saved_at: row.get(2)?,
        work_date: row.get(3)?,
        subject_line: row.get(4)?,
        status: row.get(5)?,
        associate: row.get(6)?,
        platform: row.get(7)?,
        minutes: row.get(8)?,
        task_type: row.get(9)?,
        notes: row.get(10)?,
        sheet_row_number: row.get(11)?,
        sync_status: row.get(12)?,
        next_retry_at: row.get(13)?,
        retry_count: row.get(14)?,
        has_pending_edit: row.get(15)?,
        pre_edit_subject_line: row.get(16)?,
        pre_edit_platform: row.get(17)?,
        pre_edit_task_type: row.get(18)?,
        pre_edit_minutes: row.get(19)?,
        pending_delete: row.get(20)?,
        eod_only: row.get(21)?,
    })
}

fn platform_name(value: Option<Platform>) -> &'static str {
    value.map(Platform::as_str).unwrap_or("")
}

fn task_type_name(value: Option<TaskType>) -> &'static str {
    value.map(TaskType::as_str).unwrap_or("")
}

fn entry_from_row(row: EntryRow) -> Result<Entry, Error> {
    let eod_only = row.eod_only == 1;
    let platform = optional_platform(&row.platform, eod_only)?;
    let task_type = optional_task_type(&row.task_type, eod_only)?;
    let sync_status = SyncStatus::parse(&row.sync_status).ok_or(Error::CorruptDatabase)?;
    if row.status != COMPLETED_STATUS || row.minutes < 0 || (row.minutes == 0 && !eod_only) {
        return Err(Error::CorruptDatabase);
    }
    let minutes = u32::try_from(row.minutes).map_err(|_| Error::CorruptDatabase)?;
    let retry_count = u32::try_from(row.retry_count).map_err(|_| Error::CorruptDatabase)?;
    let saved_at = DateTime::parse_from_rfc3339(&row.saved_at)
        .map_err(|_| Error::CorruptDatabase)?
        .with_timezone(&Utc);
    let work_date = NaiveDate::parse_from_str(&row.work_date, "%Y-%m-%d")
        .map_err(|_| Error::CorruptDatabase)?;
    let next_retry_at = match row.next_retry_at {
        Some(value) => Some(
            DateTime::parse_from_rfc3339(&value)
                .map_err(|_| Error::CorruptDatabase)?
                .with_timezone(&Utc),
        ),
        None => None,
    };
    let pre_edit = match row.has_pending_edit {
        0 => {
            if row.pre_edit_subject_line.is_some()
                || row.pre_edit_platform.is_some()
                || row.pre_edit_task_type.is_some()
                || row.pre_edit_minutes.is_some()
            {
                return Err(Error::CorruptDatabase);
            }
            None
        }
        1 => {
            let subject_line = row.pre_edit_subject_line.ok_or(Error::CorruptDatabase)?;
            let pre_platform =
                Platform::parse(&row.pre_edit_platform.ok_or(Error::CorruptDatabase)?)
                    .ok_or(Error::CorruptDatabase)?;
            let pre_task_type =
                TaskType::parse(&row.pre_edit_task_type.ok_or(Error::CorruptDatabase)?)
                    .ok_or(Error::CorruptDatabase)?;
            let pre_minutes = row.pre_edit_minutes.ok_or(Error::CorruptDatabase)?;
            if pre_minutes <= 0 {
                return Err(Error::CorruptDatabase);
            }
            Some(PreEdit {
                subject_line,
                platform: pre_platform,
                task_type: pre_task_type,
                minutes: u32::try_from(pre_minutes).map_err(|_| Error::CorruptDatabase)?,
            })
        }
        _ => return Err(Error::CorruptDatabase),
    };
    Ok(Entry {
        entry_id: row.entry_id,
        save_order: row.save_order,
        saved_at,
        work_date,
        subject_line: row.subject_line,
        status: row.status,
        associate: row.associate,
        platform,
        minutes,
        task_type,
        notes: row.notes,
        sheet_row_number: row.sheet_row_number,
        sync_status,
        next_retry_at,
        retry_count,
        pre_edit,
        pending_delete: row.pending_delete == 1,
        eod_only: row.eod_only == 1,
    })
}

fn format_utc(value: DateTime<Utc>) -> String {
    value.to_rfc3339_opts(SecondsFormat::Secs, true)
}
