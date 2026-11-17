use chrono::NaiveDate;

use crate::auth::{system_secret_store, Credentials, SystemSecretStore};
use crate::clock::{Clock, SystemClock};
use crate::daily_limit::{band_for_total, DAILY_TARGET_MINUTES};
use crate::db::Database;
use crate::eod::{render_eod, EodDraft};
use crate::error::Error;
use crate::model::Entry;
use crate::outcome::{EditOutcome, SaveOutcome};
use crate::paths::AppPaths;
use crate::validation::{
    validate_edit, validate_task, EditInput, FieldError, TaskInput, ValidationFailure,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryDay {
    pub work_date: NaiveDate,
    pub total_minutes: i64,
    pub entries: Vec<Entry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Removal {
    Removed,
    Queued,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaySummary {
    pub total_minutes: i64,
    pub band: crate::daily_limit::LimitBand,
    pub remaining_minutes: i64,
    pub overage_minutes: i64,
}

pub struct Tracker<C> {
    db: Database,
    clock: C,
}

impl Tracker<SystemClock> {
    pub fn open(db: Database) -> Self {
        Self::new(db, SystemClock)
    }
}

fn logged_minutes(entry: &Entry) -> i64 {
    if entry.eod_only {
        0
    } else {
        i64::from(entry.minutes)
    }
}

impl<C: Clock> Tracker<C> {
    pub fn new(db: Database, clock: C) -> Self {
        Self { db, clock }
    }

    pub fn database(&self) -> &Database {
        &self.db
    }

    pub fn set_associate_name(&self, name: &str) -> Result<(), Error> {
        self.db.set_associate_name(name)
    }

    pub fn associate_name(&self) -> Result<Option<String>, Error> {
        self.db.configured_associate()
    }

    /// Local save. This does not call the network. Minutes past nine hours are saved and queued for the sheet.
    pub fn save_tasks(
        &self,
        tasks: &[TaskInput],
        acknowledge_daily_warning: bool,
    ) -> Result<SaveOutcome, Error> {
        let associate = self.associate()?;
        if tasks.is_empty() {
            return Err(Error::NothingToSave);
        }
        let valid = validate_batch(tasks)?;
        self.db.save_new_entries(
            &associate,
            self.clock.work_date(),
            self.clock.now_utc(),
            &valid,
            acknowledge_daily_warning,
        )
    }

    /// Edit Subject Line, Platform, Task Type, Minutes, Notes, or Date.
    ///
    /// The daily limit applies only when the minutes or the work date change.
    pub fn edit_entry(
        &self,
        entry_id: &str,
        edit: &EditInput,
        acknowledge_daily_warning: bool,
    ) -> Result<EditOutcome, Error> {
        let valid = validate_edit(edit).map_err(Error::Validation)?;
        self.db
            .apply_edit(entry_id, &valid, acknowledge_daily_warning)
    }

    /// Email text for the current work day. This does not send anything.
    pub fn end_of_day(&self) -> Result<EodDraft, Error> {
        let associate = self.associate()?;
        let work_date = self.clock.work_date();
        let entries = self.db.entries_on_date(&associate, work_date)?;
        Ok(render_eod(work_date, &entries))
    }

    pub fn history(&self, work_date: NaiveDate) -> Result<Vec<Entry>, Error> {
        let associate = self.associate()?;
        self.db.entries_on_date(&associate, work_date)
    }

    /// One work day, including a day with no rows. The total is that day's minutes only.
    pub fn history_day(&self, work_date: NaiveDate) -> Result<HistoryDay, Error> {
        let entries = self.history(work_date)?;
        let total_minutes = entries.iter().map(logged_minutes).sum();
        Ok(HistoryDay {
            work_date,
            total_minutes,
            entries,
        })
    }

    /// The work day History shows when it opens. Before 6:00 AM local this is still yesterday.
    pub fn current_work_date(&self) -> NaiveDate {
        self.clock.work_date()
    }

    /// All of this associate's entries, newest work day first.
    pub fn history_days(&self) -> Result<Vec<HistoryDay>, Error> {
        let associate = self.associate()?;
        let entries = self.db.entries_for_associate(&associate)?;
        let mut days = Vec::new();
        for entry in entries {
            if days
                .last()
                .is_none_or(|day: &HistoryDay| day.work_date != entry.work_date)
            {
                days.push(HistoryDay {
                    work_date: entry.work_date,
                    total_minutes: 0,
                    entries: Vec::new(),
                });
            }
            let day = days.last_mut().expect("day was just pushed");
            day.total_minutes += logged_minutes(&entry);
            day.entries.push(entry);
        }
        Ok(days)
    }

    /// Delete a local entry, or queue a sheet delete after the Entry ID check.
    pub fn delete_entry(&self, entry_id: &str) -> Result<Removal, Error> {
        let entry = self.own_entry(entry_id)?;
        if entry.eod_only {
            self.db.delete_entry_row(entry_id)?;
            Ok(Removal::Removed)
        } else if entry.sheet_row_number.is_none() {
            self.db.delete_local_entry(entry_id)?;
            Ok(Removal::Removed)
        } else {
            self.db.queue_sheet_delete(entry_id)?;
            Ok(Removal::Queued)
        }
    }

    /// Queue a Needs review entry for the same row check.
    pub fn retry_entry(&self, entry_id: &str) -> Result<(), Error> {
        let entry = self.own_entry(entry_id)?;
        if entry.eod_only && !entry.pending_delete {
            self.db.settle_local(entry_id)?;
            return Ok(());
        }
        self.db.retry_needs_review(entry_id)
    }

    fn own_entry(&self, entry_id: &str) -> Result<Entry, Error> {
        let associate = self.associate()?;
        let entry = self.db.get_entry(entry_id)?.ok_or(Error::EntryNotFound)?;
        if entry
            .associate
            .trim()
            .eq_ignore_ascii_case(associate.trim())
        {
            Ok(entry)
        } else {
            Err(Error::EntryNotFound)
        }
    }

    pub fn day_summary(&self, work_date: NaiveDate) -> Result<DaySummary, Error> {
        let associate = self.associate()?;
        let total_minutes = self.db.daily_total_minutes(&associate, work_date)?;
        Ok(DaySummary {
            total_minutes,
            band: band_for_total(total_minutes),
            remaining_minutes: (DAILY_TARGET_MINUTES - total_minutes).max(0),
            overage_minutes: (total_minutes - DAILY_TARGET_MINUTES).max(0),
        })
    }

    fn associate(&self) -> Result<String, Error> {
        let name = self
            .db
            .configured_associate()?
            .ok_or(Error::MissingAssociate)?;
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(Error::MissingAssociate);
        }
        Ok(trimmed.to_string())
    }
}

pub struct App<S> {
    pub tracker: Tracker<SystemClock>,
    pub credentials: Credentials<S>,
}

impl App<SystemSecretStore> {
    /// Opens the per-user database and the OS key store. No network call.
    pub fn open_default() -> Result<Self, Error> {
        let paths = AppPaths::for_current_user()?;
        paths.ensure()?;
        let db = Database::open(&paths.database_file())?;
        Ok(Self {
            tracker: Tracker::open(db.clone()),
            credentials: Credentials::new(db, system_secret_store()?),
        })
    }
}

fn validate_batch(tasks: &[TaskInput]) -> Result<Vec<crate::validation::ValidTask>, Error> {
    let mut valid = Vec::with_capacity(tasks.len());
    let mut errors: Vec<FieldError> = Vec::new();
    for (index, task) in tasks.iter().enumerate() {
        match validate_task(task) {
            Ok(item) => valid.push(item),
            Err(failure) => {
                for mut error in failure.errors {
                    error.task_index = index;
                    errors.push(error);
                }
            }
        }
    }
    if errors.is_empty() {
        Ok(valid)
    } else {
        Err(Error::Validation(ValidationFailure { errors }))
    }
}
