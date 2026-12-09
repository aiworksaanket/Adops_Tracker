use chrono::{DateTime, Utc};

use crate::db::{Database, PendingWrite};
use crate::error::Error;
use crate::model::{Entry, Platform, PreEdit, TaskType, COMPLETED_STATUS};
use crate::sheet::{
    associate_label, find_associate_tab, format_sheet_date, insert_index, is_associate_month_tab,
    match_dropdown_option, new_month_tab_name, previous_month, sheets_date_serial, RowTemplate,
    SheetCell, MINS_COLUMN_INDEX,
};

/// One sheet the sync worker can read and update. HTTP stays behind this.
pub trait SheetPort {
    fn tab_titles(&mut self) -> Result<Vec<String>, Error>;
    fn read_grid(&mut self, title: &str) -> Result<Vec<Vec<String>>, Error>;
    /// Column L for each title. One sheet call can cover the whole list.
    fn read_entry_id_columns(&mut self, titles: &[String]) -> Result<Vec<(String, Vec<String>)>, Error> {
        let mut columns = Vec::with_capacity(titles.len());
        for title in titles {
            let grid = self.read_grid(title)?;
            let ids = grid
                .into_iter()
                .map(|row| row.get(11).cloned().unwrap_or_default())
                .collect();
            columns.push((title.clone(), ids));
        }
        Ok(columns)
    }
    fn insert_row(
        &mut self,
        title: &str,
        index: usize,
        values: [SheetCell; 12],
    ) -> Result<(), Error>;
    fn write_row(
        &mut self,
        title: &str,
        index: usize,
        values: [SheetCell; 12],
    ) -> Result<(), Error>;
    fn row_template(&mut self, title: &str) -> Result<RowTemplate, Error>;
    fn delete_row(&mut self, title: &str, index: usize) -> Result<(), Error>;
    fn hide_entry_id_column(&mut self, title: &str) -> Result<(), Error>;
    fn ensure_entry_id_header(&mut self, title: &str) -> Result<(), Error>;
    fn associate_values(&mut self) -> Result<Vec<String>, Error>;
    /// Copy `source_title` to `new_title`, then clear the copied task rows.
    /// An existing tab is left as it is. This never deletes or renames a tab.
    fn duplicate_month_tab(&mut self, source_title: &str, new_title: &str) -> Result<(), Error>;
    /// Copy a month tab. `index` is where the new tab should sit. An existing tab is left as it is.
    fn duplicate_month_tab_at(
        &mut self,
        source_title: &str,
        new_title: &str,
        index: Option<usize>,
    ) -> Result<(), Error> {
        let _ = index;
        self.duplicate_month_tab(source_title, new_title)
    }
    /// Point a broken Mins total at the rows above the footer. A healthy sum is left as it is.
    fn repair_totals(&mut self, _title: &str, _written_row: i64) -> Result<(), Error> {
        Ok(())
    }
    /// Remove older rows that repeat an Entry ID. The newest copy stays.
    fn collapse_duplicate_entry_ids(&mut self, _title: &str) -> Result<(), Error> {
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncOutcome {
    Synced {
        entry_id: String,
        sheet_row: i64,
    },
    MissingTab {
        entry_id: String,
        tab: String,
    },
    NeedsReview {
        entry_id: String,
        message: String,
    },
    Failed {
        entry_id: String,
        message: String,
    },
    /// The old month row was removed and the new write did not finish.
    Detached {
        entry_id: String,
        message: String,
    },
    Deleted {
        entry_id: String,
    },
    /// The sheet row is gone and the task stays in the local database.
    KeptLocal {
        entry_id: String,
    },
}

impl SyncOutcome {
    pub fn notice(&self) -> Option<String> {
        match self {
            SyncOutcome::MissingTab { tab, .. } => Some(format!(
                "{tab} is not in the sheet, and it could not be created from the previous month. These entries stay queued."
            )),
            SyncOutcome::NeedsReview { message, .. } => Some(message.clone()),
            SyncOutcome::Failed { message, .. } | SyncOutcome::Detached { message, .. } => {
                Some(message.clone())
            }
            SyncOutcome::Synced { .. }
            | SyncOutcome::Deleted { .. }
            | SyncOutcome::KeptLocal { .. } => None,
        }
    }
}

/// Flush due queue items in save order. A transport error stops this pass.
pub fn flush_pending(
    db: &Database,
    sheet: &mut impl SheetPort,
    now: DateTime<Utc>,
) -> Result<Vec<SyncOutcome>, Error> {
    let _ = prepare_sync(db)?;
    let pending = db.pending_writes(now)?;
    let mut outcomes = Vec::new();
    for item in pending {
        let entry = match item {
            PendingWrite::Create(entry) | PendingWrite::Update(entry) => entry,
        };
        let entry_id = entry.entry_id.clone();
        if !db.claim_for_sync(&entry_id, now)? {
            continue;
        }
        match sync_entry(sheet, &entry) {
            Ok(outcome) => {
                apply(db, &outcome, now)?;
                let stop = matches!(outcome, SyncOutcome::Failed { .. });
                outcomes.push(outcome);
                if stop {
                    break;
                }
            }
            Err(error) => {
                db.record_sync_failure(&entry_id, now)?;
                outcomes.push(SyncOutcome::Failed {
                    entry_id,
                    message: error.to_string(),
                });
                break;
            }
        }
    }
    let warning = outcomes.iter().filter_map(SyncOutcome::notice).next_back();
    let finished = outcomes.iter().any(|item| {
        matches!(
            item,
            SyncOutcome::Synced { .. }
                | SyncOutcome::Deleted { .. }
                | SyncOutcome::KeptLocal { .. }
        )
    });
    if warning.is_none() && finished && db.queued_count()? == 0 && db.needs_review_count()? == 0 {
        db.set_sync_notice(None)?;
    } else if let Some(warning) = warning {
        db.set_sync_notice(Some(&warning))?;
    }
    Ok(outcomes)
}

/// The old footer alert is no longer a sync failure. Clear it and let queued rows retry.
pub fn dismiss_retired_footer_notice(db: &Database) -> Result<bool, Error> {
    let Some(notice) = db.sync_notice()? else {
        return Ok(false);
    };
    if !notice.contains("Total Min") && !notice.contains("Total Hr") {
        return Ok(false);
    }
    db.set_sync_notice(None)?;
    db.release_queued_retries()?;
    Ok(true)
}

fn apply(db: &Database, outcome: &SyncOutcome, now: DateTime<Utc>) -> Result<(), Error> {
    match outcome {
        SyncOutcome::Synced {
            entry_id,
            sheet_row,
        } => db.mark_synced(entry_id, *sheet_row),
        SyncOutcome::NeedsReview { entry_id, .. } => db.mark_needs_review(entry_id),
        SyncOutcome::MissingTab { entry_id, .. } | SyncOutcome::Failed { entry_id, .. } => {
            db.record_sync_failure(entry_id, now)
        }
        SyncOutcome::Detached { entry_id, .. } => {
            db.clear_sheet_row(entry_id)?;
            db.record_sync_failure(entry_id, now)
        }
        SyncOutcome::Deleted { entry_id } => db.delete_entry_row(entry_id),
        SyncOutcome::KeptLocal { entry_id } => db.settle_local(entry_id),
    }
}

const MISSING_DELETE_SUFFIX: &str = " The Entry ID was not on the sheet, so it was not deleted.";

/// Drop EOD-only sheet jobs, and finish a delete that already recorded a missing Entry ID.
pub fn prepare_sync(db: &Database) -> Result<bool, Error> {
    let parked = db.park_eod_only_jobs()?;
    let Some(notice) = db.sync_notice()? else {
        return Ok(parked);
    };
    let Some(subject) = notice.strip_suffix(MISSING_DELETE_SUFFIX) else {
        return Ok(parked);
    };
    let settled = db.finish_missing_delete(subject)?;
    db.set_sync_notice(None)?;
    Ok(parked || settled)
}

struct Hit {
    title: String,
    sheet_row: i64,
}

fn sync_entry(sheet: &mut impl SheetPort, entry: &Entry) -> Result<SyncOutcome, Error> {
    if entry.eod_only && !entry.pending_delete {
        return Ok(SyncOutcome::KeptLocal {
            entry_id: entry.entry_id.clone(),
        });
    }
    if entry.pending_delete {
        return delete_from_sheet(sheet, entry);
    }
    let destination = match ensure_destination(sheet, entry) {
        Ok(title) => title,
        Err(outcome) => return Ok(outcome),
    };
    let hits = locate(sheet, entry)?;
    if hits.len() > 1 {
        return Ok(review(
            entry,
            "That Entry ID is on more than one row, so nothing was written.",
        ));
    }
    if let Some(hit) = hits.into_iter().next() {
        if hit.title.trim() == destination.trim() {
            let grid = sheet.read_grid(&destination)?;
            if entry.pre_edit.is_none() {
                sheet.repair_totals(&destination, hit.sheet_row)?;
                return Ok(SyncOutcome::Synced {
                    entry_id: entry.entry_id.clone(),
                    sheet_row: hit.sheet_row,
                });
            }
            return update_existing(sheet, entry, &destination, &grid, hit.sheet_row);
        }
        return move_row(sheet, entry, &destination, &hit);
    }
    if entry.sheet_row_number.is_some() {
        return Ok(review(
            entry,
            "The Entry ID was not on the sheet, so the edit was not written.",
        ));
    }
    insert_new(sheet, entry, &destination)
}

fn move_row(
    sheet: &mut impl SheetPort,
    entry: &Entry,
    destination: &str,
    hit: &Hit,
) -> Result<SyncOutcome, Error> {
    let grid = sheet.read_grid(&hit.title)?;
    let Some(row) = grid.get(usize::try_from(hit.sheet_row - 1).unwrap_or(usize::MAX)) else {
        return Ok(review(
            entry,
            "The Entry ID was not on the sheet, so the edit was not written.",
        ));
    };
    if cell(row, 11) != entry.entry_id {
        return Ok(review(
            entry,
            "The sheet row does not have this Entry ID, so nothing was written.",
        ));
    }
    if let Some(previous) = &entry.pre_edit {
        if !fields_match(row, previous) {
            return Ok(review(
                entry,
                "The sheet row changed before this edit, so nothing was written.",
            ));
        }
    }
    let index = usize::try_from(hit.sheet_row - 1).map_err(|_| Error::InvalidSheetRow)?;
    sheet.delete_row(&hit.title, index)?;
    match insert_new(sheet, entry, destination) {
        Ok(outcome @ SyncOutcome::Synced { .. }) => Ok(outcome),
        Ok(outcome) => Ok(SyncOutcome::Detached {
            entry_id: entry.entry_id.clone(),
            message: outcome.notice().unwrap_or_else(|| {
                format!(
                    "{} was removed from the old month and will be written again.",
                    entry.subject_line
                )
            }),
        }),
        Err(error) => Ok(SyncOutcome::Detached {
            entry_id: entry.entry_id.clone(),
            message: error.to_string(),
        }),
    }
}

fn delete_from_sheet(sheet: &mut impl SheetPort, entry: &Entry) -> Result<SyncOutcome, Error> {
    let hits = locate(sheet, entry)?;
    if hits.len() > 1 {
        return Ok(review(
            entry,
            "That Entry ID is on more than one row, so it was not deleted.",
        ));
    }
    let Some(hit) = hits.into_iter().next() else {
        return Ok(finished_delete(entry));
    };
    let grid = sheet.read_grid(&hit.title)?;
    let row = grid.get(usize::try_from(hit.sheet_row - 1).unwrap_or(usize::MAX));
    if row.is_none_or(|row| cell(row, 11) != entry.entry_id) {
        return Ok(finished_delete(entry));
    }
    let index = usize::try_from(hit.sheet_row - 1).map_err(|_| Error::InvalidSheetRow)?;
    sheet.delete_row(&hit.title, index)?;
    Ok(finished_delete(entry))
}

fn finished_delete(entry: &Entry) -> SyncOutcome {
    if entry.eod_only {
        SyncOutcome::KeptLocal {
            entry_id: entry.entry_id.clone(),
        }
    } else {
        SyncOutcome::Deleted {
            entry_id: entry.entry_id.clone(),
        }
    }
}

fn insert_new(
    sheet: &mut impl SheetPort,
    entry: &Entry,
    title: &str,
) -> Result<SyncOutcome, Error> {
    let grid = sheet.read_grid(title)?;
    let index = insert_index(&grid);
    let cells = match sheet_cells(sheet, entry, title)? {
        Ok(cells) => cells,
        Err(outcome) => return Ok(outcome),
    };
    sheet.insert_row(title, index, cells)?;
    let hits = locate(sheet, entry)?;
    let sheet_row = match hits.as_slice() {
        [hit] => hit.sheet_row,
        [] => {
            return Err(Error::Sheet(
                "The saved row was not on the sheet after duplicate cleanup, so it will be sent again."
                    .into(),
            ));
        }
        _ => {
            return Err(Error::Sheet(
                "That Entry ID is still on more than one row, so it will be sent again.".into(),
            ));
        }
    };
    sheet.repair_totals(title, sheet_row)?;
    sheet.ensure_entry_id_header(title)?;
    sheet.hide_entry_id_column(title)?;
    Ok(SyncOutcome::Synced {
        entry_id: entry.entry_id.clone(),
        sheet_row,
    })
}

fn ensure_destination(sheet: &mut impl SheetPort, entry: &Entry) -> Result<String, SyncOutcome> {
    let titles = sheet.tab_titles().map_err(|error| SyncOutcome::Failed {
        entry_id: entry.entry_id.clone(),
        message: error.to_string(),
    })?;
    if let Some(title) = find_associate_tab(&titles, &entry.associate, entry.work_date) {
        return Ok(title.to_string());
    }
    let previous = previous_month(entry.work_date);
    let Some(source) = find_associate_tab(&titles, &entry.associate, previous) else {
        return Err(SyncOutcome::MissingTab {
            entry_id: entry.entry_id.clone(),
            tab: new_month_tab_name(&entry.associate, entry.work_date),
        });
    };
    let label = associate_label(source).unwrap_or(entry.associate.trim());
    let new_title = new_month_tab_name(label, entry.work_date);
    match sheet.duplicate_month_tab(source, &new_title) {
        Ok(()) => Ok(new_title),
        Err(error) => Err(SyncOutcome::Failed {
            entry_id: entry.entry_id.clone(),
            message: format!(
                "{new_title} could not be created. {error} These entries stay queued."
            ),
        }),
    }
}

fn locate(sheet: &mut impl SheetPort, entry: &Entry) -> Result<Vec<Hit>, Error> {
    let titles = sheet
        .tab_titles()?
        .into_iter()
        .filter(|title| same_associate_tab(title, &entry.associate))
        .collect::<Vec<_>>();
    let mut hits = Vec::new();
    for (title, ids) in sheet.read_entry_id_columns(&titles)? {
        for sheet_row in entry_id_rows_in_column(&ids, &entry.entry_id) {
            hits.push(Hit {
                title: title.clone(),
                sheet_row,
            });
        }
    }
    Ok(hits)
}

fn same_associate_tab(title: &str, associate: &str) -> bool {
    is_associate_month_tab(title)
        && associate_label(title)
            .is_some_and(|label| collapse_match(label) == collapse_match(associate))
}

fn collapse_match(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

fn update_existing(
    sheet: &mut impl SheetPort,
    entry: &Entry,
    title: &str,
    grid: &[Vec<String>],
    sheet_row: i64,
) -> Result<SyncOutcome, Error> {
    let Some(row) = grid.get(usize::try_from(sheet_row - 1).unwrap_or(usize::MAX)) else {
        return Ok(review(
            entry,
            "The Entry ID was not on the sheet, so the edit was not written.",
        ));
    };
    if cell(row, 11) != entry.entry_id {
        return Ok(review(
            entry,
            "The sheet row does not have this Entry ID, so nothing was written.",
        ));
    }
    if let Some(previous) = &entry.pre_edit {
        if !fields_match(row, previous) {
            return Ok(review(
                entry,
                "The sheet row changed before this edit, so nothing was written.",
            ));
        }
    }
    let index = usize::try_from(sheet_row - 1).map_err(|_| Error::InvalidSheetRow)?;
    let cells = match sheet_cells(sheet, entry, title)? {
        Ok(cells) => cells,
        Err(outcome) => return Ok(outcome),
    };
    sheet.write_row(title, index, cells)?;
    Ok(SyncOutcome::Synced {
        entry_id: entry.entry_id.clone(),
        sheet_row,
    })
}

fn review(entry: &Entry, message: &str) -> SyncOutcome {
    SyncOutcome::NeedsReview {
        entry_id: entry.entry_id.clone(),
        message: format!("{} {message}", entry.subject_line),
    }
}

fn sheet_cells(
    sheet: &mut impl SheetPort,
    entry: &Entry,
    title: &str,
) -> Result<Result<[SheetCell; 12], SyncOutcome>, Error> {
    let template = sheet.row_template(title)?;
    match prepare_sheet_row(entry, &template) {
        Ok(cells) => Ok(Ok(cells)),
        Err(message) => Ok(Err(review(entry, &message))),
    }
}

pub fn prepare_sheet_row(entry: &Entry, template: &RowTemplate) -> Result<[SheetCell; 12], String> {
    let mut problems = Vec::new();
    let status = require_option(
        "Status",
        COMPLETED_STATUS,
        &template.status_options,
        &mut problems,
    );
    let associate = require_option(
        "Associate",
        entry.associate.trim(),
        &template.associate_options,
        &mut problems,
    );
    let platform = require_option(
        "Platform",
        entry.platform.map(Platform::as_str).unwrap_or(""),
        &template.platform_options,
        &mut problems,
    );
    let task_type = require_option(
        "Task Type",
        entry.task_type.map(TaskType::as_str).unwrap_or(""),
        &template.task_type_options,
        &mut problems,
    );
    if !problems.is_empty() {
        return Err(problems.join(" "));
    }
    let date_text = format_sheet_date(entry.work_date);
    let date = if template.dates_are_serials {
        SheetCell::number(sheets_date_serial(entry.work_date), date_text)
    } else {
        SheetCell::text(date_text)
    };
    let notes = entry.notes.clone().unwrap_or_default();
    Ok([
        date.clone(),
        SheetCell::text(entry.subject_line.clone()),
        SheetCell::text(status),
        SheetCell::text(associate),
        date,
        SheetCell::blank(),
        SheetCell::text(platform),
        SheetCell::number(i64::from(entry.minutes), entry.minutes.to_string()),
        SheetCell::text(task_type),
        SheetCell::blank(),
        if notes.is_empty() {
            SheetCell::blank()
        } else {
            SheetCell::text(notes)
        },
        SheetCell::text(entry.entry_id.clone()),
    ])
}

fn require_option(
    label: &str,
    value: &str,
    options: &[String],
    problems: &mut Vec<String>,
) -> String {
    match match_dropdown_option(value, options) {
        Some(exact) => exact.to_string(),
        None => {
            problems.push(format!("{label} \"{value}\" is not in the sheet dropdown."));
            String::new()
        }
    }
}

#[cfg(test)]
fn display_row(cells: &[SheetCell; 12]) -> Vec<String> {
    cells.iter().map(|cell| cell.display.clone()).collect()
}

fn entry_id_rows_in_column(ids: &[String], entry_id: &str) -> Vec<i64> {
    ids.iter()
        .enumerate()
        .filter_map(|(index, cell)| {
            if cell.trim() == entry_id {
                i64::try_from(index).ok().map(|index| index + 1)
            } else {
                None
            }
        })
        .collect()
}

fn fields_match(row: &[String], previous: &PreEdit) -> bool {
    cell(row, 1) == previous.subject_line.trim()
        && cell(row, 6) == previous.platform.as_str()
        && cell(row, MINS_COLUMN_INDEX) == previous.minutes.to_string()
        && cell(row, 8) == previous.task_type.as_str()
}

fn cell(row: &[String], index: usize) -> &str {
    row.get(index).map(String::as_str).unwrap_or("").trim()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::FixedClock;
    use crate::sheet::{month_clear_plan, MonthClear};
    use crate::validation::{validate_edit, EditInput, TaskInput};
    use crate::Tracker;
    use chrono::{Datelike, NaiveDate, TimeZone};

    struct MemorySheet {
        tabs: Vec<Tab>,
        template: RowTemplate,
    }

    struct Tab {
        title: String,
        rows: Vec<Vec<String>>,
        hidden_entry_id: bool,
    }

    impl MemorySheet {
        fn tracker() -> Self {
            Self {
                template: hand_entered_template(),
                tabs: vec![
                    Tab {
                        title: "Tier - 1 (Oct 2026)".to_string(),
                        rows: vec![vec!["Date".into(), "Sanket".into()]],
                        hidden_entry_id: false,
                    },
                    Tab {
                        title: "Sanket - Oct".to_string(),
                        rows: vec![
                            header_row(),
                            vec!["10-19-2026".into(), "Already there".into()],
                            vec![String::new(); 12],
                            total_min_row(),
                        ],
                        hidden_entry_id: false,
                    },
                ],
            }
        }

        fn tab_mut(&mut self, title: &str) -> Result<&mut Tab, Error> {
            self.tabs
                .iter_mut()
                .find(|tab| tab.title == title)
                .ok_or_else(|| Error::Sheet(format!("{title} is not open.")))
        }
    }

    fn total_min_row() -> Vec<String> {
        let mut row = vec![String::new(); 12];
        row[5] = "Total Min =".into();
        row
    }

    fn header_row() -> Vec<String> {
        vec![
            "Date".into(),
            "Subject Line".into(),
            "Status".into(),
            "Associate".into(),
            "Completed Date".into(),
            "Number".into(),
            "Platform".into(),
            "Mins".into(),
            "Task Type".into(),
            "Format".into(),
            "Notes".into(),
            String::new(),
        ]
    }

    fn hand_entered_template() -> RowTemplate {
        RowTemplate {
            dates_are_serials: true,
            status_options: vec!["Completed".into(), "In Progress".into()],
            associate_options: vec![
                "Swapnil".into(),
                "Virendra".into(),
                "Sanket ".into(),
                "Abhijit ".into(),
                "Himanshu".into(),
            ],
            platform_options: crate::Platform::all()
                .iter()
                .map(|item| item.as_str().to_string())
                .collect(),
            task_type_options: crate::TaskType::all()
                .iter()
                .map(|item| item.as_str().to_string())
                .collect(),
        }
    }

    impl SheetPort for MemorySheet {
        fn tab_titles(&mut self) -> Result<Vec<String>, Error> {
            Ok(self.tabs.iter().map(|tab| tab.title.clone()).collect())
        }

        fn read_grid(&mut self, title: &str) -> Result<Vec<Vec<String>>, Error> {
            Ok(self.tab_mut(title)?.rows.clone())
        }

        fn insert_row(
            &mut self,
            title: &str,
            index: usize,
            values: [SheetCell; 12],
        ) -> Result<(), Error> {
            let tab = self.tab_mut(title)?;
            if index > tab.rows.len() {
                return Err(Error::InvalidSheetRow);
            }
            tab.rows.insert(index, display_row(&values));
            Ok(())
        }

        fn write_row(
            &mut self,
            title: &str,
            index: usize,
            values: [SheetCell; 12],
        ) -> Result<(), Error> {
            let tab = self.tab_mut(title)?;
            let row = tab.rows.get_mut(index).ok_or(Error::InvalidSheetRow)?;
            *row = display_row(&values);
            Ok(())
        }

        fn row_template(&mut self, title: &str) -> Result<RowTemplate, Error> {
            let _ = self.tab_mut(title)?;
            Ok(self.template.clone())
        }

        fn delete_row(&mut self, title: &str, index: usize) -> Result<(), Error> {
            let tab = self.tab_mut(title)?;
            if index >= tab.rows.len() {
                return Err(Error::InvalidSheetRow);
            }
            tab.rows.remove(index);
            Ok(())
        }

        fn hide_entry_id_column(&mut self, title: &str) -> Result<(), Error> {
            self.tab_mut(title)?.hidden_entry_id = true;
            Ok(())
        }

        fn ensure_entry_id_header(&mut self, title: &str) -> Result<(), Error> {
            let tab = self.tab_mut(title)?;
            if let Some(row) = tab.rows.first_mut() {
                if row.len() < 12 {
                    row.resize(12, String::new());
                }
                if row[11].trim().is_empty() {
                    row[11] = crate::sheet::ENTRY_ID_HEADER.to_string();
                }
            }
            Ok(())
        }

        fn associate_values(&mut self) -> Result<Vec<String>, Error> {
            let mut names = Vec::new();
            for tab in &self.tabs {
                if !is_associate_month_tab(&tab.title) {
                    continue;
                }
                for row in &tab.rows {
                    if let Some(name) = row.get(3) {
                        names.push(name.clone());
                    }
                }
            }
            Ok(names)
        }

        fn duplicate_month_tab(
            &mut self,
            source_title: &str,
            new_title: &str,
        ) -> Result<(), Error> {
            if self.tabs.iter().any(|tab| tab.title == new_title) {
                return Ok(());
            }
            let source = self
                .tabs
                .iter()
                .find(|tab| tab.title == source_title)
                .ok_or_else(|| Error::Sheet(format!("{source_title} is not open.")))?;
            let hidden_entry_id = source.hidden_entry_id;
            let mut rows = source.rows.clone();
            let plan = month_clear_plan(&rows)?;
            apply_clear(&mut rows, &plan);
            self.tabs.push(Tab {
                title: new_title.to_string(),
                rows,
                hidden_entry_id,
            });
            Ok(())
        }
    }

    fn apply_clear(rows: &mut Vec<Vec<String>>, plan: &MonthClear) {
        if plan.delete_end > plan.delete_start && plan.delete_start < rows.len() {
            let end = plan.delete_end.min(rows.len());
            rows.drain(plan.delete_start..end);
        }
        for _ in 0..plan.blank_insert_count {
            let at = plan.blank_insert_at.min(rows.len());
            rows.insert(at, vec![String::new(); 12]);
        }
        write_formula(rows, plan.sum_row, &plan.sum_formula);
        if let (Some(row), Some(formula)) = (plan.hour_row, plan.hour_formula.as_deref()) {
            write_formula(rows, row, formula);
        }
    }

    fn write_formula(rows: &mut [Vec<String>], row_number: i64, formula: &str) {
        let Some(index) = usize::try_from(row_number - 1).ok() else {
            return;
        };
        let Some(row) = rows.get_mut(index) else {
            return;
        };
        if row.len() < 8 {
            row.resize(8, String::new());
        }
        row[MINS_COLUMN_INDEX] = formula.to_string();
    }

    fn clock() -> FixedClock {
        FixedClock {
            now: Utc.with_ymd_and_hms(2026, 10, 19, 12, 0, 0).unwrap(),
            today: NaiveDate::from_ymd_opt(2026, 10, 19).unwrap(),
        }
    }

    fn saved_entry() -> (Database, Entry) {
        let db = Database::open_in_memory().unwrap();
        db.set_associate_name("Sanket ").unwrap();
        let tracker = Tracker::new(db.clone(), clock());
        let input = TaskInput {
            subject_line: "Phase B Campaign".into(),
            platform: "Facebook".into(),
            minutes: "30".into(),
            task_type: "QA".into(),
            notes: String::new(),
            eod_only: false,
        };
        let crate::outcome::SaveOutcome::Saved(entries) =
            tracker.save_tasks(&[input], false).unwrap()
        else {
            panic!("saved");
        };
        (db, entries.into_iter().next().unwrap())
    }

    #[test]
    fn a_new_row_lands_above_the_footer_and_a_retry_does_not_duplicate_it() {
        let (db, entry) = saved_entry();
        let mut sheet = MemorySheet::tracker();
        let now = clock().now;
        let first = flush_pending(&db, &mut sheet, now).unwrap();
        assert!(matches!(first[0], SyncOutcome::Synced { sheet_row: 3, .. }));
        let tab = sheet.tab_mut("Sanket - Oct").unwrap();
        assert_eq!(tab.rows[2][1], "Phase B Campaign");
        assert_eq!(tab.rows[0][MINS_COLUMN_INDEX], "Mins");
        assert_eq!(tab.rows[2][MINS_COLUMN_INDEX], "30");
        assert_eq!(tab.rows[2][3], "Sanket ");
        assert_eq!(tab.rows[2][4], "10-19-2026");
        assert_eq!(tab.rows[2][11], entry.entry_id);
        assert!(tab.rows[4].iter().any(|cell| cell == "Total Min ="));
        assert!(tab.hidden_entry_id);
        assert_eq!(tab.rows[0][11], "Entry ID");
        assert_eq!(tab.rows.len(), 5);

        assert!(!db.claim_for_sync(&entry.entry_id, now).unwrap());
        db.requeue_for_test(&entry.entry_id).unwrap();
        assert!(db.claim_for_sync(&entry.entry_id, now).unwrap());
        let held = flush_pending(&db, &mut sheet, now).unwrap();
        assert!(held.is_empty());
        assert_eq!(sheet.tab_mut("Sanket - Oct").unwrap().rows.len(), 5);
        db.requeue_for_test(&entry.entry_id).unwrap();
        let second = flush_pending(&db, &mut sheet, now).unwrap();
        assert!(matches!(
            second[0],
            SyncOutcome::Synced { sheet_row: 3, .. }
        ));
        assert_eq!(sheet.tab_mut("Sanket - Oct").unwrap().rows.len(), 5);
    }

    #[test]
    fn an_edit_updates_that_tasks_time_in_the_mins_column() {
        let (db, entry) = saved_entry();
        let mut sheet = MemorySheet::tracker();
        flush_pending(&db, &mut sheet, clock().now).unwrap();
        let valid = validate_edit(&EditInput {
            subject_line: "Phase B Campaign".into(),
            platform: "Facebook".into(),
            minutes: "45".into(),
            task_type: "QA".into(),
            notes: String::new(),
            work_date: "10-19-2026".into(),
            eod_only: false,
        })
        .unwrap();
        assert!(matches!(
            db.apply_edit(&entry.entry_id, &valid, true).unwrap(),
            crate::outcome::EditOutcome::Saved(_)
        ));
        flush_pending(&db, &mut sheet, clock().now).unwrap();
        let rows = &sheet.tab_mut("Sanket - Oct").unwrap().rows;
        assert_eq!(rows[0][MINS_COLUMN_INDEX], "Mins");
        assert_eq!(rows[2][MINS_COLUMN_INDEX], "45");
        assert!(rows[2]
            .iter()
            .all(|cell| !cell.contains("Total Min") && !cell.contains("Total Hr")));
        assert!(rows[4].iter().any(|cell| cell == "Total Min ="));
    }

    #[test]
    fn a_missing_month_tab_stays_queued() {
        let (db, _) = saved_entry();
        let mut sheet = MemorySheet {
            tabs: Vec::new(),
            template: hand_entered_template(),
        };
        let outcomes = flush_pending(&db, &mut sheet, clock().now).unwrap();
        assert!(matches!(outcomes[0], SyncOutcome::MissingTab { .. }));
        assert_eq!(db.queued_count().unwrap(), 1);
        assert!(db.sync_notice().unwrap().unwrap().contains("Oct 2026"));
    }

    #[test]
    fn an_edit_stops_when_the_entry_id_does_not_match() {
        let (db, entry) = saved_entry();
        let mut sheet = MemorySheet::tracker();
        flush_pending(&db, &mut sheet, clock().now).unwrap();
        let valid = validate_edit(&EditInput {
            subject_line: "Phase B Campaign".into(),
            platform: "DV360".into(),
            minutes: "30".into(),
            task_type: "QA".into(),
            notes: String::new(),
            work_date: "10-19-2026".into(),
            eod_only: false,
        })
        .unwrap();
        assert!(matches!(
            db.apply_edit(&entry.entry_id, &valid, true).unwrap(),
            crate::outcome::EditOutcome::Saved(_)
        ));
        let tab = sheet.tab_mut("Sanket - Oct").unwrap();
        tab.rows[2][11] = "someone-else".into();
        let outcomes = flush_pending(&db, &mut sheet, clock().now).unwrap();
        assert!(matches!(outcomes[0], SyncOutcome::NeedsReview { .. }));
        assert_eq!(
            sheet.tab_mut("Sanket - Oct").unwrap().rows[2][6],
            "Facebook"
        );
    }

    #[test]
    fn associate_values_ignore_tabs_that_only_contain_the_month() {
        let mut sheet = MemorySheet::tracker();
        let names = sheet.associate_values().unwrap();
        assert!(names.iter().any(|name| name == "Associate"));
        assert!(!names.iter().any(|name| name == "Sanket"));
    }

    #[test]
    fn renaming_updates_a_queued_row_and_rechecks_a_synced_row() {
        let (db, entry) = saved_entry();
        let mut sheet = MemorySheet::tracker();
        flush_pending(&db, &mut sheet, clock().now).unwrap();
        assert_eq!(db.count_entries_for_associate("sanket ").unwrap(), 1);
        assert_eq!(db.rename_associate("Sanket", "Sanket B").unwrap(), 1);
        let outcomes = flush_pending(&db, &mut sheet, clock().now).unwrap();
        assert!(matches!(outcomes[0], SyncOutcome::MissingTab { .. }));
        assert!(outcomes[0]
            .notice()
            .unwrap()
            .contains("Sanket B - Oct 2026"));
        assert_eq!(sheet.tab_mut("Sanket - Oct").unwrap().rows[2][3], "Sanket ");
        assert_eq!(
            sheet.tab_mut("Sanket - Oct").unwrap().rows[2][11],
            entry.entry_id
        );
    }

    #[test]
    fn a_date_change_moves_the_row_onto_the_new_month_tab() {
        let (db, entry) = saved_entry();
        let mut sheet = MemorySheet::tracker();
        flush_pending(&db, &mut sheet, clock().now).unwrap();
        sheet.tabs.push(Tab {
            title: "Sanket - Nov 2026".into(),
            rows: vec![header_row(), vec![String::new(); 12], total_min_row()],
            hidden_entry_id: false,
        });
        let valid = validate_edit(&EditInput {
            subject_line: "Phase B Campaign".into(),
            platform: "Facebook".into(),
            minutes: "30".into(),
            task_type: "QA".into(),
            notes: "checked".into(),
            work_date: "11-01-2026".into(),
            eod_only: false,
        })
        .unwrap();
        assert!(matches!(
            db.apply_edit(&entry.entry_id, &valid, true).unwrap(),
            crate::outcome::EditOutcome::Saved(_)
        ));
        let outcomes = flush_pending(&db, &mut sheet, clock().now).unwrap();
        assert!(matches!(
            outcomes[0],
            SyncOutcome::Synced { sheet_row: 2, .. }
        ));
        let october = &sheet.tab_mut("Sanket - Oct").unwrap().rows;
        assert!(october
            .iter()
            .all(|row| row.get(11).map(String::as_str) != Some(entry.entry_id.as_str())));
        let november = &sheet.tab_mut("Sanket - Nov 2026").unwrap().rows;
        assert_eq!(november[1][0], "11-01-2026");
        assert_eq!(november[1][4], "11-01-2026");
        assert_eq!(november[1][10], "checked");
        assert_eq!(november[1][11], entry.entry_id);
        assert!(november[3].iter().any(|cell| cell == "Total Min ="));
    }

    #[test]
    fn a_missing_destination_tab_leaves_the_old_row() {
        let (db, entry) = saved_entry();
        let mut sheet = MemorySheet::tracker();
        flush_pending(&db, &mut sheet, clock().now).unwrap();
        let valid = validate_edit(&EditInput {
            subject_line: "Phase B Campaign".into(),
            platform: "Facebook".into(),
            minutes: "30".into(),
            task_type: "QA".into(),
            notes: String::new(),
            work_date: "01-15-2027".into(),
            eod_only: false,
        })
        .unwrap();
        assert!(matches!(
            db.apply_edit(&entry.entry_id, &valid, true).unwrap(),
            crate::outcome::EditOutcome::Saved(_)
        ));
        let outcomes = flush_pending(&db, &mut sheet, clock().now).unwrap();
        assert!(matches!(outcomes[0], SyncOutcome::MissingTab { .. }));
        assert_eq!(
            sheet.tab_mut("Sanket - Oct").unwrap().rows[2][11],
            entry.entry_id
        );
        assert_eq!(db.queued_count().unwrap(), 1);
        assert!(db.sync_notice().unwrap().unwrap().contains("Jan 2027"));
        assert_eq!(sheet.tabs.len(), 2);
    }

    #[test]
    fn delete_removes_the_sheet_row_only_when_the_entry_id_matches() {
        let (db, entry) = saved_entry();
        let mut sheet = MemorySheet::tracker();
        flush_pending(&db, &mut sheet, clock().now).unwrap();
        db.queue_sheet_delete(&entry.entry_id).unwrap();
        sheet.tab_mut("Sanket - Oct").unwrap().rows[2][11] = "someone-else".into();
        let before = sheet.tab_mut("Sanket - Oct").unwrap().rows.clone();
        let removed_locally = flush_pending(&db, &mut sheet, clock().now).unwrap();
        assert!(matches!(removed_locally[0], SyncOutcome::Deleted { .. }));
        assert_eq!(sheet.tab_mut("Sanket - Oct").unwrap().rows, before);
        assert!(db.get_entry(&entry.entry_id).unwrap().is_none());
        assert!(db.sync_notice().unwrap().is_none());

        let (db, entry) = saved_entry();
        let mut sheet = MemorySheet::tracker();
        flush_pending(&db, &mut sheet, clock().now).unwrap();
        db.queue_sheet_delete(&entry.entry_id).unwrap();
        let removed = flush_pending(&db, &mut sheet, clock().now).unwrap();
        assert!(matches!(removed[0], SyncOutcome::Deleted { .. }));
        assert!(sheet
            .tab_mut("Sanket - Oct")
            .unwrap()
            .rows
            .iter()
            .all(|row| { row.get(11).map(String::as_str) != Some(entry.entry_id.as_str()) }));
        assert!(db.get_entry(&entry.entry_id).unwrap().is_none());
    }

    #[test]
    fn a_sheet_without_a_footer_appends_after_the_last_data_row() {
        let (db, entry) = saved_entry();
        let mut sheet = MemorySheet {
            template: hand_entered_template(),
            tabs: vec![Tab {
                title: "Sanket - Oct".into(),
                rows: vec![
                    header_row(),
                    vec!["10-01-2026".into(), "Existing".into()],
                    vec![String::new(); 12],
                ],
                hidden_entry_id: false,
            }],
        };
        let outcomes = flush_pending(&db, &mut sheet, clock().now).unwrap();
        assert!(matches!(
            outcomes[0],
            SyncOutcome::Synced { sheet_row: 3, .. }
        ));
        let rows = &sheet.tab_mut("Sanket - Oct").unwrap().rows;
        assert_eq!(rows[1][1], "Existing");
        assert_eq!(rows[2][1], "Phase B Campaign");
        assert_eq!(rows[2][MINS_COLUMN_INDEX], "30");
        assert_eq!(rows[2][11], entry.entry_id);
        assert!(rows
            .iter()
            .flatten()
            .all(|cell| cell != "Total Min =" && cell != "Total Hr ="));
        assert!(rows[3].iter().all(|cell| cell.is_empty()));
        assert!(db.sync_notice().unwrap().is_none());
    }

    #[test]
    fn a_prepared_row_uses_the_dropdown_spelling_a_date_serial_and_a_numeric_mins() {
        let (_db, entry) = saved_entry();
        let cells = prepare_sheet_row(&entry, &hand_entered_template()).unwrap();
        assert_eq!(cells[3].display, "Sanket ");
        assert_eq!(cells[0].number, Some(sheets_date_serial(entry.work_date)));
        assert_eq!(cells[4].number, cells[0].number);
        assert_eq!(cells[MINS_COLUMN_INDEX].number, Some(30));
        assert!(cells[5].display.is_empty());
        assert!(cells[9].display.is_empty());
        assert!(cells[2].display == "Completed");
    }

    #[test]
    fn a_platform_missing_from_the_dropdown_is_not_written() {
        let (db, entry) = saved_entry();
        let mut sheet = MemorySheet::tracker();
        let mut template = hand_entered_template();
        template
            .platform_options
            .retain(|option| option != "Facebook");
        sheet.template = template;
        let outcomes = flush_pending(&db, &mut sheet, clock().now).unwrap();
        assert!(matches!(outcomes[0], SyncOutcome::NeedsReview { .. }));
        assert!(outcomes[0]
            .notice()
            .unwrap()
            .contains("Platform \"Facebook\" is not in the sheet dropdown."));
        assert_eq!(sheet.tab_mut("Sanket - Oct").unwrap().rows.len(), 4);
        assert!(
            db.get_entry(&entry.entry_id).unwrap().unwrap().sync_status
                == crate::SyncStatus::NeedsReview
        );
    }

    #[test]
    fn a_retired_footer_alert_is_cleared_and_the_task_syncs_into_mins() {
        let (db, entry) = saved_entry();
        db.record_sync_failure(&entry.entry_id, clock().now)
            .unwrap();
        db.set_sync_notice(Some(
            "Oct 2026 has no Total Min / Total Hr footer. These entries stay queued.",
        ))
        .unwrap();
        assert!(db.pending_writes(clock().now).unwrap().is_empty());
        assert!(dismiss_retired_footer_notice(&db).unwrap());
        assert!(db.sync_notice().unwrap().is_none());

        let mut sheet = MemorySheet::tracker();
        let outcomes = flush_pending(&db, &mut sheet, clock().now).unwrap();
        assert!(matches!(outcomes[0], SyncOutcome::Synced { .. }));
        let row = &sheet.tab_mut("Sanket - Oct").unwrap().rows[2];
        assert_eq!(row[MINS_COLUMN_INDEX], "30");
        assert!(row
            .iter()
            .all(|cell| !cell.contains("Total Min") && !cell.contains("Total Hr")));
        assert!(db.sync_notice().unwrap().is_none());
    }

    fn month_template(subjects: &[&str]) -> Vec<Vec<String>> {
        let mut rows = vec![header_row(), vec![String::new(); 12]];
        for subject in subjects {
            let mut row = vec![String::new(); 12];
            row[1] = (*subject).to_string();
            rows.push(row);
        }
        rows.push(vec![String::new(); 12]);
        rows.push(vec![String::new(); 12]);
        let mut footer = total_min_row();
        footer[MINS_COLUMN_INDEX] = "=SUM(H2:H9)".into();
        rows.push(footer);
        let mut hours = vec![String::new(); 12];
        hours[5] = "Total Hr =".into();
        hours[MINS_COLUMN_INDEX] = "=H10/60".into();
        rows.push(hours);
        rows
    }

    fn save_for(name: &str, today: NaiveDate) -> (Database, Entry) {
        let db = Database::open_in_memory().unwrap();
        db.set_associate_name(name).unwrap();
        let tracker = Tracker::new(
            db.clone(),
            FixedClock {
                now: Utc
                    .with_ymd_and_hms(
                        today.year(),
                        today.month() as u32,
                        today.day() as u32,
                        12,
                        0,
                        0,
                    )
                    .unwrap(),
                today,
            },
        );
        let input = TaskInput {
            subject_line: "Phase B Campaign".into(),
            platform: "Facebook".into(),
            minutes: "30".into(),
            task_type: "QA".into(),
            notes: String::new(),
            eod_only: false,
        };
        let crate::outcome::SaveOutcome::Saved(entries) =
            tracker.save_tasks(&[input], false).unwrap()
        else {
            panic!("saved");
        };
        (db, entries.into_iter().next().unwrap())
    }

    #[test]
    fn the_next_month_tab_is_created_from_this_users_previous_tab() {
        let november = NaiveDate::from_ymd_opt(2026, 11, 2).unwrap();
        let (db, entry) = save_for("Sanket", november);
        let mut sheet = MemorySheet {
            template: hand_entered_template(),
            tabs: vec![
                Tab {
                    title: "Sanket - Oct".into(),
                    rows: month_template(&["Keep me"]),
                    hidden_entry_id: true,
                },
                Tab {
                    title: "Himanshu - Oct".into(),
                    rows: month_template(&["Himanshu only"]),
                    hidden_entry_id: true,
                },
            ],
        };
        let sanket_before = sheet.tab_mut("Sanket - Oct").unwrap().rows.clone();
        let himanshu_before = sheet.tab_mut("Himanshu - Oct").unwrap().rows.clone();
        let outcomes = flush_pending(&db, &mut sheet, clock().now).unwrap();
        assert!(matches!(outcomes[0], SyncOutcome::Synced { .. }));
        assert_eq!(sheet.tab_mut("Sanket - Oct").unwrap().rows, sanket_before);
        assert_eq!(
            sheet.tab_mut("Himanshu - Oct").unwrap().rows,
            himanshu_before
        );
        let created = &sheet.tab_mut("Sanket - Nov 2026").unwrap().rows;
        assert!(created
            .iter()
            .all(|row| row.get(1).map(String::as_str) != Some("Keep me")));
        assert!(created
            .iter()
            .any(|row| row.get(1).map(String::as_str) == Some("Phase B Campaign")));
        assert!(created
            .iter()
            .any(|row| row.get(11).map(String::as_str) == Some(entry.entry_id.as_str())));
        assert!(created
            .iter()
            .any(|row| row.get(MINS_COLUMN_INDEX).map(String::as_str) == Some("=SUM(H2:H4)")));
        assert!(created
            .iter()
            .any(|row| row.iter().any(|cell| cell.contains("Total Min ="))));
        assert_eq!(
            sheet
                .tabs
                .iter()
                .filter(|tab| tab.title == "Sanket - Oct")
                .count(),
            1
        );
    }

    #[test]
    fn a_user_never_writes_to_another_users_tab() {
        let (db, entry) = save_for("Himanshu", NaiveDate::from_ymd_opt(2026, 10, 19).unwrap());
        let mut sanket_rows = month_template(&["Sanket row"]);
        sanket_rows[1][11] = entry.entry_id.clone();
        let mut sheet = MemorySheet {
            template: hand_entered_template(),
            tabs: vec![
                Tab {
                    title: "Sanket - Oct".into(),
                    rows: sanket_rows,
                    hidden_entry_id: true,
                },
                Tab {
                    title: "Himanshu - Oct".into(),
                    rows: month_template(&[]),
                    hidden_entry_id: true,
                },
            ],
        };
        let sanket_before = sheet.tab_mut("Sanket - Oct").unwrap().rows.clone();
        let outcomes = flush_pending(&db, &mut sheet, clock().now).unwrap();
        assert!(matches!(outcomes[0], SyncOutcome::Synced { .. }));
        assert_eq!(sheet.tab_mut("Sanket - Oct").unwrap().rows, sanket_before);
        let himanshu = &sheet.tab_mut("Himanshu - Oct").unwrap().rows;
        assert!(himanshu
            .iter()
            .any(|row| row.get(11).map(String::as_str) == Some(entry.entry_id.as_str())));
        assert!(himanshu
            .iter()
            .all(|row| row.get(1).map(String::as_str) != Some("Sanket row")));
    }

    #[test]
    fn a_failed_month_creation_stays_queued_and_does_not_touch_other_tabs() {
        let november = NaiveDate::from_ymd_opt(2026, 11, 2).unwrap();
        let (db, _) = save_for("Sanket", november);
        let mut sheet = MemorySheet {
            template: hand_entered_template(),
            tabs: vec![Tab {
                title: "Himanshu - Oct".into(),
                rows: month_template(&["Himanshu only"]),
                hidden_entry_id: true,
            }],
        };
        let before = sheet.tab_mut("Himanshu - Oct").unwrap().rows.clone();
        let outcomes = flush_pending(&db, &mut sheet, clock().now).unwrap();
        assert!(matches!(outcomes[0], SyncOutcome::MissingTab { .. }));
        assert_eq!(db.queued_count().unwrap(), 1);
        let notice = db.sync_notice().unwrap().unwrap();
        assert!(notice.contains("Sanket - Nov 2026"));
        assert!(notice.contains("could not be created"));
        assert_eq!(sheet.tabs.len(), 1);
        assert_eq!(sheet.tab_mut("Himanshu - Oct").unwrap().rows, before);
    }

    struct Untouched;

    impl SheetPort for Untouched {
        fn tab_titles(&mut self) -> Result<Vec<String>, Error> {
            panic!("an EOD-only entry called the sheet");
        }
        fn read_grid(&mut self, _: &str) -> Result<Vec<Vec<String>>, Error> {
            panic!("an EOD-only entry called the sheet");
        }
        fn insert_row(&mut self, _: &str, _: usize, _: [SheetCell; 12]) -> Result<(), Error> {
            panic!("an EOD-only entry called the sheet");
        }
        fn write_row(&mut self, _: &str, _: usize, _: [SheetCell; 12]) -> Result<(), Error> {
            panic!("an EOD-only entry called the sheet");
        }
        fn row_template(&mut self, _: &str) -> Result<RowTemplate, Error> {
            panic!("an EOD-only entry called the sheet");
        }
        fn delete_row(&mut self, _: &str, _: usize) -> Result<(), Error> {
            panic!("an EOD-only entry called the sheet");
        }
        fn hide_entry_id_column(&mut self, _: &str) -> Result<(), Error> {
            panic!("an EOD-only entry called the sheet");
        }
        fn ensure_entry_id_header(&mut self, _: &str) -> Result<(), Error> {
            panic!("an EOD-only entry called the sheet");
        }
        fn associate_values(&mut self) -> Result<Vec<String>, Error> {
            panic!("an EOD-only entry called the sheet");
        }
        fn duplicate_month_tab(&mut self, _: &str, _: &str) -> Result<(), Error> {
            panic!("an EOD-only entry called the sheet");
        }
    }

    fn eod_input(subject: &str) -> TaskInput {
        TaskInput {
            subject_line: subject.into(),
            platform: "Facebook".into(),
            minutes: "10".into(),
            task_type: "Preview Link QA".into(),
            notes: String::new(),
            eod_only: true,
        }
    }

    fn save_eod(subject: &str) -> (Database, Entry) {
        let db = Database::open_in_memory().unwrap();
        db.set_associate_name("Sanket").unwrap();
        let tracker = Tracker::new(db.clone(), clock());
        let crate::outcome::SaveOutcome::Saved(entries) =
            tracker.save_tasks(&[eod_input(subject)], false).unwrap()
        else {
            panic!("saved");
        };
        (db, entries.into_iter().next().unwrap())
    }

    #[test]
    fn an_eod_only_edit_or_delete_makes_no_sheet_calls() {
        let (db, entry) = save_eod("Preview links QA");
        let tracker = Tracker::new(db.clone(), clock());
        assert!(entry.eod_only);
        assert_eq!(db.pending_writes(clock().now).unwrap().len(), 0);
        let _ = tracker
            .edit_entry(
                &entry.entry_id,
                &EditInput {
                    subject_line: "Preview links QA".into(),
                    platform: "YouTube".into(),
                    minutes: "12".into(),
                    task_type: "Preview Link QA".into(),
                    notes: String::new(),
                    work_date: "10-19-2026".into(),
                    eod_only: true,
                },
                false,
            )
            .unwrap();
        flush_pending(&db, &mut Untouched, clock().now).unwrap();
        assert_eq!(db.pending_writes(clock().now).unwrap().len(), 0);
        assert!(matches!(
            tracker.delete_entry(&entry.entry_id).unwrap(),
            crate::Removal::Removed
        ));
        flush_pending(&db, &mut Untouched, clock().now).unwrap();
        assert!(db.get_entry(&entry.entry_id).unwrap().is_none());
    }

    #[test]
    fn toggling_a_normal_entry_to_eod_only_deletes_the_sheet_row() {
        let (db, entry) = saved_entry();
        let mut sheet = MemorySheet::tracker();
        flush_pending(&db, &mut sheet, clock().now).unwrap();
        let tracker = Tracker::new(db.clone(), clock());
        let _ = tracker
            .edit_entry(
                &entry.entry_id,
                &EditInput {
                    subject_line: entry.subject_line.clone(),
                    platform: "Facebook".into(),
                    minutes: "30".into(),
                    task_type: "QA".into(),
                    notes: String::new(),
                    work_date: "10-19-2026".into(),
                    eod_only: true,
                },
                false,
            )
            .unwrap();
        let outcomes = flush_pending(&db, &mut sheet, clock().now).unwrap();
        assert!(matches!(outcomes[0], SyncOutcome::KeptLocal { .. }));
        assert!(sheet.tab_mut("Sanket - Oct").unwrap().rows.iter().all(
            |row| row.get(11).map(String::as_str) != Some(entry.entry_id.as_str())
        ));
        let kept = db.get_entry(&entry.entry_id).unwrap().unwrap();
        assert!(kept.eod_only);
        assert!(kept.sheet_row_number.is_none());
        assert_eq!(db.pending_writes(clock().now).unwrap().len(), 0);
        assert!(db.sync_notice().unwrap().is_none());
    }

    #[test]
    fn toggling_an_eod_only_entry_back_inserts_a_new_sheet_row() {
        let (db, entry) = save_eod("Local only");
        let tracker = Tracker::new(db.clone(), clock());
        let _ = tracker
            .edit_entry(
                &entry.entry_id,
                &EditInput {
                    subject_line: "Local only".into(),
                    platform: "Facebook".into(),
                    minutes: "10".into(),
                    task_type: "Preview Link QA".into(),
                    notes: String::new(),
                    work_date: "10-19-2026".into(),
                    eod_only: false,
                },
                false,
            )
            .unwrap();
        let mut sheet = MemorySheet::tracker();
        let outcomes = flush_pending(&db, &mut sheet, clock().now).unwrap();
        assert!(matches!(outcomes[0], SyncOutcome::Synced { .. }));
        assert!(sheet.tab_mut("Sanket - Oct").unwrap().rows.iter().any(
            |row| row.get(11).map(String::as_str) == Some(entry.entry_id.as_str())
        ));
        let synced = db.get_entry(&entry.entry_id).unwrap().unwrap();
        assert!(!synced.eod_only);
        assert!(synced.sheet_row_number.is_some());
    }

    #[test]
    fn a_recorded_missing_delete_clears_without_another_sheet_call() {
        let (db, entry) = saved_entry();
        db.mark_synced(&entry.entry_id, 3).unwrap();
        db.queue_sheet_delete(&entry.entry_id).unwrap();
        db.mark_needs_review(&entry.entry_id).unwrap();
        db.set_sync_notice(Some(
            "Phase B Campaign The Entry ID was not on the sheet, so it was not deleted.",
        ))
        .unwrap();
        assert!(prepare_sync(&db).unwrap());
        flush_pending(&db, &mut Untouched, clock().now).unwrap();
        assert!(db.get_entry(&entry.entry_id).unwrap().is_none());
        assert!(db.sync_notice().unwrap().is_none());
        assert_eq!(db.queued_count().unwrap(), 0);
        assert_eq!(db.needs_review_count().unwrap(), 0);
    }

    #[test]
    fn an_eod_only_entry_survives_a_restart_without_being_queued() {
        let (db, entry) = save_eod("Preview links QA");
        db.mark_queued_for_test(&entry.entry_id).unwrap();
        assert_eq!(db.pending_writes(clock().now).unwrap().len(), 0);
        flush_pending(&db, &mut Untouched, clock().now).unwrap();
        let kept = db.get_entry(&entry.entry_id).unwrap().unwrap();
        assert!(kept.eod_only);
        assert_eq!(kept.sync_status, crate::SyncStatus::Synced);
        assert_eq!(db.queued_count().unwrap(), 0);
    }
}
