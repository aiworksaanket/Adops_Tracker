use chrono::{DateTime, Utc};

use crate::db::{Database, PendingWrite};
use crate::error::Error;
use crate::model::{Entry, PreEdit, COMPLETED_STATUS};
use crate::sheet::{format_sheet_date, insert_index, is_exact_month_tab, month_tab_name};

/// One sheet the sync worker can read and update. HTTP stays behind this.
pub trait SheetPort {
    fn tab_titles(&mut self) -> Result<Vec<String>, Error>;
    fn read_grid(&mut self, title: &str) -> Result<Vec<Vec<String>>, Error>;
    fn insert_row(&mut self, title: &str, index: usize, values: [String; 12]) -> Result<(), Error>;
    fn write_row(&mut self, title: &str, index: usize, values: [String; 12]) -> Result<(), Error>;
    fn delete_row(&mut self, title: &str, index: usize) -> Result<(), Error>;
    fn hide_entry_id_column(&mut self, title: &str) -> Result<(), Error>;
    fn ensure_entry_id_header(&mut self, title: &str) -> Result<(), Error>;
    fn associate_values(&mut self) -> Result<Vec<String>, Error>;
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
    NoFooter {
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
}

impl SyncOutcome {
    pub fn notice(&self) -> Option<String> {
        match self {
            SyncOutcome::MissingTab { tab, .. } => Some(format!(
                "{tab} is not in the sheet. These entries stay queued."
            )),
            SyncOutcome::NoFooter { tab, .. } => Some(format!(
                "{tab} has no Total Min / Total Hr footer. These entries stay queued."
            )),
            SyncOutcome::NeedsReview { message, .. } => Some(message.clone()),
            SyncOutcome::Failed { message, .. } | SyncOutcome::Detached { message, .. } => {
                Some(message.clone())
            }
            SyncOutcome::Synced { .. } | SyncOutcome::Deleted { .. } => None,
        }
    }
}

/// Flush due queue items in save order. A transport error stops this pass.
pub fn flush_pending(
    db: &Database,
    sheet: &mut impl SheetPort,
    now: DateTime<Utc>,
) -> Result<Vec<SyncOutcome>, Error> {
    let pending = db.pending_writes(now)?;
    let mut outcomes = Vec::new();
    for item in pending {
        let entry = match item {
            PendingWrite::Create(entry) | PendingWrite::Update(entry) => entry,
        };
        let entry_id = entry.entry_id.clone();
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
    if warning.is_none()
        && outcomes
            .iter()
            .any(|item| matches!(item, SyncOutcome::Synced { .. }))
        && db.queued_count()? == 0
    {
        db.set_sync_notice(None)?;
    } else if let Some(warning) = warning {
        db.set_sync_notice(Some(&warning))?;
    }
    Ok(outcomes)
}

fn apply(db: &Database, outcome: &SyncOutcome, now: DateTime<Utc>) -> Result<(), Error> {
    match outcome {
        SyncOutcome::Synced {
            entry_id,
            sheet_row,
        } => db.mark_synced(entry_id, *sheet_row),
        SyncOutcome::NeedsReview { entry_id, .. } => db.mark_needs_review(entry_id),
        SyncOutcome::MissingTab { entry_id, .. }
        | SyncOutcome::NoFooter { entry_id, .. }
        | SyncOutcome::Failed { entry_id, .. } => db.record_sync_failure(entry_id, now),
        SyncOutcome::Detached { entry_id, .. } => {
            db.clear_sheet_row(entry_id)?;
            db.record_sync_failure(entry_id, now)
        }
        SyncOutcome::Deleted { entry_id } => db.delete_entry_row(entry_id),
    }
}

struct Hit {
    title: String,
    sheet_row: i64,
}

fn sync_entry(sheet: &mut impl SheetPort, entry: &Entry) -> Result<SyncOutcome, Error> {
    if entry.pending_delete {
        return delete_from_sheet(sheet, entry);
    }
    let tab = month_tab_name(entry.work_date);
    let titles = sheet.tab_titles()?;
    let Some(destination) = titles
        .into_iter()
        .find(|title| title.trim() == tab && is_exact_month_tab(title))
    else {
        return Ok(SyncOutcome::MissingTab {
            entry_id: entry.entry_id.clone(),
            tab,
        });
    };
    let hits = locate(sheet, &entry.entry_id)?;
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
    let hits = locate(sheet, &entry.entry_id)?;
    if hits.len() > 1 {
        return Ok(review(
            entry,
            "That Entry ID is on more than one row, so it was not deleted.",
        ));
    }
    let Some(hit) = hits.into_iter().next() else {
        return Ok(review(
            entry,
            "The Entry ID was not on the sheet, so it was not deleted.",
        ));
    };
    let grid = sheet.read_grid(&hit.title)?;
    let Some(row) = grid.get(usize::try_from(hit.sheet_row - 1).unwrap_or(usize::MAX)) else {
        return Ok(review(
            entry,
            "The Entry ID was not on the sheet, so it was not deleted.",
        ));
    };
    if cell(row, 11) != entry.entry_id {
        return Ok(review(
            entry,
            "The sheet row does not have this Entry ID, so it was not deleted.",
        ));
    }
    let index = usize::try_from(hit.sheet_row - 1).map_err(|_| Error::InvalidSheetRow)?;
    sheet.delete_row(&hit.title, index)?;
    Ok(SyncOutcome::Deleted {
        entry_id: entry.entry_id.clone(),
    })
}

fn insert_new(
    sheet: &mut impl SheetPort,
    entry: &Entry,
    title: &str,
) -> Result<SyncOutcome, Error> {
    let grid = sheet.read_grid(title)?;
    let index = insert_index(&grid);
    let sheet_row = i64::try_from(index).map_err(|_| Error::InvalidSheetRow)? + 1;
    sheet.insert_row(title, index, row_values(entry))?;
    sheet.ensure_entry_id_header(title)?;
    sheet.hide_entry_id_column(title)?;
    Ok(SyncOutcome::Synced {
        entry_id: entry.entry_id.clone(),
        sheet_row,
    })
}

fn locate(sheet: &mut impl SheetPort, entry_id: &str) -> Result<Vec<Hit>, Error> {
    let mut hits = Vec::new();
    for title in sheet.tab_titles()? {
        if !is_exact_month_tab(&title) {
            continue;
        }
        let grid = sheet.read_grid(&title)?;
        for sheet_row in entry_id_rows(&grid, entry_id) {
            hits.push(Hit {
                title: title.clone(),
                sheet_row,
            });
        }
    }
    Ok(hits)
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
    sheet.write_row(title, index, row_values(entry))?;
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

pub fn row_values(entry: &Entry) -> [String; 12] {
    let date = format_sheet_date(entry.work_date);
    [
        date.clone(),
        entry.subject_line.clone(),
        COMPLETED_STATUS.to_string(),
        entry.associate.trim().to_string(),
        date,
        String::new(),
        entry.platform.as_str().to_string(),
        entry.minutes.to_string(),
        entry.task_type.as_str().to_string(),
        String::new(),
        entry.notes.clone().unwrap_or_default(),
        entry.entry_id.clone(),
    ]
}

fn entry_id_rows(grid: &[Vec<String>], entry_id: &str) -> Vec<i64> {
    grid.iter()
        .enumerate()
        .filter_map(|(index, row)| {
            if cell(row, 11) == entry_id {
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
        && cell(row, 7) == previous.minutes.to_string()
        && cell(row, 8) == previous.task_type.as_str()
}

fn cell(row: &[String], index: usize) -> &str {
    row.get(index).map(String::as_str).unwrap_or("").trim()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::FixedClock;
    use crate::validation::{validate_edit, EditInput, TaskInput};
    use crate::Tracker;
    use chrono::{NaiveDate, TimeZone};

    struct MemorySheet {
        tabs: Vec<Tab>,
    }

    struct Tab {
        title: String,
        rows: Vec<Vec<String>>,
        hidden_entry_id: bool,
    }

    impl MemorySheet {
        fn tracker() -> Self {
            Self {
                tabs: vec![
                    Tab {
                        title: "Tier - 1 (Oct 2026)".to_string(),
                        rows: vec![vec!["Date".into(), "Sanket".into()]],
                        hidden_entry_id: false,
                    },
                    Tab {
                        title: "Oct 2026".to_string(),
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
            values: [String; 12],
        ) -> Result<(), Error> {
            let tab = self.tab_mut(title)?;
            if index > tab.rows.len() {
                return Err(Error::InvalidSheetRow);
            }
            tab.rows.insert(index, values.to_vec());
            Ok(())
        }

        fn write_row(
            &mut self,
            title: &str,
            index: usize,
            values: [String; 12],
        ) -> Result<(), Error> {
            let tab = self.tab_mut(title)?;
            let row = tab.rows.get_mut(index).ok_or(Error::InvalidSheetRow)?;
            *row = values.to_vec();
            Ok(())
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
                if !is_exact_month_tab(&tab.title) {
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
        let tab = sheet.tab_mut("Oct 2026").unwrap();
        assert_eq!(tab.rows[2][1], "Phase B Campaign");
        assert_eq!(tab.rows[2][3], "Sanket");
        assert_eq!(tab.rows[2][4], "10-19-2026");
        assert_eq!(tab.rows[2][11], entry.entry_id);
        assert!(tab.rows[4].iter().any(|cell| cell == "Total Min ="));
        assert!(tab.hidden_entry_id);
        assert_eq!(tab.rows[0][11], "Entry ID");
        assert_eq!(tab.rows.len(), 5);

        db.requeue_for_test(&entry.entry_id).unwrap();
        let second = flush_pending(&db, &mut sheet, now).unwrap();
        assert!(matches!(
            second[0],
            SyncOutcome::Synced { sheet_row: 3, .. }
        ));
        assert_eq!(sheet.tab_mut("Oct 2026").unwrap().rows.len(), 5);
    }

    #[test]
    fn a_missing_month_tab_stays_queued() {
        let (db, _) = saved_entry();
        let mut sheet = MemorySheet { tabs: Vec::new() };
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
        })
        .unwrap();
        assert!(matches!(
            db.apply_edit(&entry.entry_id, &valid, true).unwrap(),
            crate::outcome::EditOutcome::Saved(_)
        ));
        let tab = sheet.tab_mut("Oct 2026").unwrap();
        tab.rows[2][11] = "someone-else".into();
        let outcomes = flush_pending(&db, &mut sheet, clock().now).unwrap();
        assert!(matches!(outcomes[0], SyncOutcome::NeedsReview { .. }));
        assert_eq!(sheet.tab_mut("Oct 2026").unwrap().rows[2][6], "Facebook");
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
        assert!(matches!(outcomes[0], SyncOutcome::Synced { .. }));
        assert_eq!(sheet.tab_mut("Oct 2026").unwrap().rows[2][3], "Sanket B");
        assert_eq!(
            sheet.tab_mut("Oct 2026").unwrap().rows[2][11],
            entry.entry_id
        );
    }

    #[test]
    fn a_date_change_moves_the_row_onto_the_new_month_tab() {
        let (db, entry) = saved_entry();
        let mut sheet = MemorySheet::tracker();
        flush_pending(&db, &mut sheet, clock().now).unwrap();
        sheet.tabs.push(Tab {
            title: "Nov 2026".into(),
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
        let october = &sheet.tab_mut("Oct 2026").unwrap().rows;
        assert!(october
            .iter()
            .all(|row| row.get(11).map(String::as_str) != Some(entry.entry_id.as_str())));
        let november = &sheet.tab_mut("Nov 2026").unwrap().rows;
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
            work_date: "11-01-2026".into(),
        })
        .unwrap();
        assert!(matches!(
            db.apply_edit(&entry.entry_id, &valid, true).unwrap(),
            crate::outcome::EditOutcome::Saved(_)
        ));
        let outcomes = flush_pending(&db, &mut sheet, clock().now).unwrap();
        assert!(matches!(outcomes[0], SyncOutcome::MissingTab { .. }));
        assert_eq!(
            sheet.tab_mut("Oct 2026").unwrap().rows[2][11],
            entry.entry_id
        );
        assert_eq!(db.queued_count().unwrap(), 1);
        assert!(db.sync_notice().unwrap().unwrap().contains("Nov 2026"));
    }

    #[test]
    fn delete_removes_the_sheet_row_only_when_the_entry_id_matches() {
        let (db, entry) = saved_entry();
        let mut sheet = MemorySheet::tracker();
        flush_pending(&db, &mut sheet, clock().now).unwrap();
        db.queue_sheet_delete(&entry.entry_id).unwrap();
        sheet.tab_mut("Oct 2026").unwrap().rows[2][11] = "someone-else".into();
        let refused = flush_pending(&db, &mut sheet, clock().now).unwrap();
        assert!(matches!(refused[0], SyncOutcome::NeedsReview { .. }));
        assert_eq!(sheet.tab_mut("Oct 2026").unwrap().rows.len(), 5);
        assert!(db.get_entry(&entry.entry_id).unwrap().is_some());

        db.retry_needs_review(&entry.entry_id).unwrap();
        sheet.tab_mut("Oct 2026").unwrap().rows[2][11] = entry.entry_id.clone();
        let removed = flush_pending(&db, &mut sheet, clock().now).unwrap();
        assert!(matches!(removed[0], SyncOutcome::Deleted { .. }));
        assert!(sheet
            .tab_mut("Oct 2026")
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
            tabs: vec![Tab {
                title: "Oct 2026".into(),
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
        let rows = &sheet.tab_mut("Oct 2026").unwrap().rows;
        assert_eq!(rows[1][1], "Existing");
        assert_eq!(rows[2][1], "Phase B Campaign");
        assert_eq!(rows[2][11], entry.entry_id);
        assert!(rows[3].iter().all(|cell| cell.is_empty()));
    }
}
