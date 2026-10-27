use chrono::{Datelike, NaiveDate, NaiveTime};

use crate::clock::work_date_for;
use crate::error::Error;
use crate::sheet::{
    associate_label, find_associate_tab, month_abbrev, new_month_tab_name, previous_month,
    SHORT_TAB_YEAR,
};
use crate::sync::{flush_pending, SheetPort};
use crate::Database;

/// Title this app creates. 2026 keeps `Name - Mon`. Later years include the year.
pub fn month_tab_title(associate: &str, work_date: NaiveDate) -> String {
    let name = associate.trim();
    if work_date.year() == SHORT_TAB_YEAR {
        format!("{name} - {}", month_abbrev(work_date))
    } else {
        new_month_tab_name(name, work_date)
    }
}

/// Create missing tabs for the work month. Existing tabs are not opened for writing.
///
/// `Ok` lists only tabs this call created. A hard failure leaves every saved task queued.
pub fn ensure_work_month_tabs(
    sheet: &mut impl SheetPort,
    current_user: &str,
    work_date: NaiveDate,
) -> Result<Vec<String>, Error> {
    let previous = previous_month(work_date);
    let mut created = Vec::new();
    let associates = associates(sheet, current_user, previous)?;
    for name in associates {
        let titles = sheet.tab_titles().map_err(check_error)?;
        if find_associate_tab(&titles, &name, work_date).is_some() {
            continue;
        }
        let own_previous = find_associate_tab(&titles, &name, previous).map(str::to_string);
        let source = own_previous.clone().or_else(|| {
            find_associate_tab(&titles, current_user, previous).map(str::to_string)
        }).or_else(|| {
            titles
                .iter()
                .find(|title| is_month_tab(title, previous))
                .cloned()
        });
        let Some(source) = source else {
            continue;
        };
        let title_name = if own_previous.is_some() {
            associate_label(&source).unwrap_or(name.as_str()).to_string()
        } else {
            name.clone()
        };
        let new_title = month_tab_title(&title_name, work_date);
        let titles = sheet.tab_titles().map_err(check_error)?;
        if find_associate_tab(&titles, &name, work_date).is_some() {
            continue;
        }
        let index = next_tab_index(&titles, previous, work_date);
        match sheet.duplicate_month_tab_at(&source, &new_title, Some(index)) {
            Ok(()) => {
                eprintln!("Created month tab {new_title}");
                created.push(new_title);
            }
            Err(error) if already_exists(&error) => {}
            Err(error) => return Err(tab_error(&new_title, &error)),
        }
    }
    Ok(created)
}

/// Create missing month tabs, then sync. A tab failure does not flush or drop the queue.
pub fn sync_after_month_tabs(
    db: &Database,
    sheet: &mut impl SheetPort,
    current_user: &str,
    work_date: NaiveDate,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<bool, Error> {
    if let Err(error) = ensure_work_month_tabs(sheet, current_user, work_date) {
        let message = error.to_string().replace(['\r', '\n'], " ");
        db.set_sync_notice(Some(message.trim()))?;
        return Ok(true);
    }
    let outcomes = flush_pending(db, sheet, now)?;
    Ok(!outcomes.is_empty())
}

fn associates(
    sheet: &mut impl SheetPort,
    current_user: &str,
    previous: NaiveDate,
) -> Result<Vec<String>, Error> {
    let titles = sheet.tab_titles().map_err(check_error)?;
    let mut names = Vec::new();
    for title in &titles {
        let Some(name) = associate_label(title) else {
            continue;
        };
        if find_associate_tab(std::slice::from_ref(title), name, previous).is_none() {
            continue;
        }
        if names.iter().any(|existing: &String| same_name(existing, name)) {
            continue;
        }
        names.push(name.to_string());
    }
    let current = current_user.trim();
    if !current.is_empty() && !names.iter().any(|name| same_name(name, current)) {
        names.push(current.to_string());
    }
    Ok(names)
}

fn next_tab_index(titles: &[String], previous: NaiveDate, current: NaiveDate) -> usize {
    let mut last = None;
    for (index, title) in titles.iter().enumerate() {
        if is_month_tab(title, previous) || is_month_tab(title, current) {
            last = Some(index);
        }
    }
    last.map(|index| index + 1).unwrap_or(titles.len())
}

fn is_month_tab(title: &str, work_date: NaiveDate) -> bool {
    associate_label(title)
        .is_some_and(|name| find_associate_tab(&[title.to_string()], name, work_date).is_some())
}

fn same_name(left: &str, right: &str) -> bool {
    let fold = |value: &str| {
        value
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_ascii_lowercase()
    };
    fold(left) == fold(right)
}

fn check_error(error: Error) -> Error {
    let text = error.to_string();
    let detail = first_line(&text);
    Error::Sheet(format!(
        "Month tabs could not be checked. {detail} These entries stay queued."
    ))
}

fn tab_error(title: &str, error: &Error) -> Error {
    let text = error.to_string();
    let detail = first_line(&text);
    Error::Sheet(format!(
        "{title} could not be created. {detail} These entries stay queued."
    ))
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or("").trim()
}

fn already_exists(error: &Error) -> bool {
    error
        .to_string()
        .to_ascii_lowercase()
        .contains("already exists")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::FixedClock;
    use crate::model::SyncStatus;
    use crate::outcome::SaveOutcome;
    use crate::sheet::{RowTemplate, SheetCell};
    use crate::sync::SheetPort;
    use crate::validation::TaskInput;
    use crate::Tracker;
    use chrono::{TimeZone, Utc};

    struct FakeSheet {
        titles: Vec<String>,
        calls: Vec<(String, String, Option<usize>)>,
        race: Vec<String>,
        fail: Option<String>,
        writes: usize,
    }

    impl FakeSheet {
        fn new(titles: &[&str]) -> Self {
            Self {
                titles: titles.iter().map(|title| (*title).to_string()).collect(),
                calls: Vec::new(),
                race: Vec::new(),
                fail: None,
                writes: 0,
            }
        }
    }

    impl SheetPort for FakeSheet {
        fn tab_titles(&mut self) -> Result<Vec<String>, Error> {
            Ok(self.titles.clone())
        }
        fn read_grid(&mut self, _: &str) -> Result<Vec<Vec<String>>, Error> {
            Ok(Vec::new())
        }
        fn insert_row(&mut self, _: &str, _: usize, _: [SheetCell; 12]) -> Result<(), Error> {
            self.writes += 1;
            Ok(())
        }
        fn write_row(&mut self, _: &str, _: usize, _: [SheetCell; 12]) -> Result<(), Error> {
            self.writes += 1;
            Ok(())
        }
        fn row_template(&mut self, _: &str) -> Result<RowTemplate, Error> {
            Err(Error::Sheet("unused".into()))
        }
        fn delete_row(&mut self, _: &str, _: usize) -> Result<(), Error> {
            Err(Error::Sheet("unused".into()))
        }
        fn hide_entry_id_column(&mut self, _: &str) -> Result<(), Error> {
            Ok(())
        }
        fn ensure_entry_id_header(&mut self, _: &str) -> Result<(), Error> {
            Ok(())
        }
        fn associate_values(&mut self) -> Result<Vec<String>, Error> {
            Ok(Vec::new())
        }
        fn duplicate_month_tab(&mut self, source: &str, new_title: &str) -> Result<(), Error> {
            self.duplicate_month_tab_at(source, new_title, None)
        }
        fn duplicate_month_tab_at(
            &mut self,
            source: &str,
            new_title: &str,
            index: Option<usize>,
        ) -> Result<(), Error> {
            self.calls
                .push((source.to_string(), new_title.to_string(), index));
            if self.race.iter().any(|title| title == new_title) {
                return Err(Error::Sheet(format!(
                    "A sheet named {new_title} already exists."
                )));
            }
            if self.fail.as_deref() == Some(new_title) {
                return Err(Error::Sheet(
                    "The caller does not have permission.".into(),
                ));
            }
            if self.titles.iter().any(|title| title == new_title) {
                return Ok(());
            }
            let index = index.unwrap_or(self.titles.len()).min(self.titles.len());
            self.titles.insert(index, new_title.to_string());
            Ok(())
        }
    }

    fn november() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 11, 2).unwrap()
    }

    #[test]
    fn missing_month_tabs_are_created_after_last_month() {
        let mut sheet = FakeSheet::new(&[
            "Cover",
            "Sanket - Oct",
            "Himanshu - Oct",
            "Virendra - Oct",
            "Notes",
        ]);
        let created = ensure_work_month_tabs(&mut sheet, "Sanket", november()).unwrap();
        assert_eq!(
            created,
            vec![
                "Sanket - Nov".to_string(),
                "Himanshu - Nov".to_string(),
                "Virendra - Nov".to_string()
            ]
        );
        assert_eq!(
            sheet.titles,
            vec![
                "Cover",
                "Sanket - Oct",
                "Himanshu - Oct",
                "Virendra - Oct",
                "Sanket - Nov",
                "Himanshu - Nov",
                "Virendra - Nov",
                "Notes",
            ]
        );
        assert!(sheet
            .calls
            .iter()
            .any(|(source, title, _)| source == "Himanshu - Oct" && title == "Himanshu - Nov"));
    }

    #[test]
    fn existing_tabs_are_not_created_again() {
        let mut sheet = FakeSheet::new(&[
            "Sanket - Oct",
            "Himanshu - Oct",
            "Virendra - Oct",
            "Himanshu - Nov",
        ]);
        let created = ensure_work_month_tabs(&mut sheet, "Sanket", november()).unwrap();
        assert_eq!(created, vec!["Sanket - Nov", "Virendra - Nov"]);
        assert!(!sheet.calls.iter().any(|(_, title, _)| title == "Himanshu - Nov"));
    }

    #[test]
    fn all_existing_tabs_are_left_alone() {
        let mut sheet = FakeSheet::new(&[
            "Sanket - Oct",
            "Sanket - Nov",
            "Himanshu - Oct",
            "Himanshu - Nov",
        ]);
        let created = ensure_work_month_tabs(&mut sheet, "Sanket", november()).unwrap();
        assert!(created.is_empty());
        assert!(sheet.calls.is_empty());
    }

    #[test]
    fn an_already_exists_race_is_success_and_the_next_tab_continues() {
        let mut sheet = FakeSheet::new(&["Sanket - Oct", "Himanshu - Oct"]);
        sheet.race.push("Sanket - Nov".into());
        let created = ensure_work_month_tabs(&mut sheet, "Sanket", november()).unwrap();
        assert_eq!(created, vec!["Himanshu - Nov"]);
        assert!(sheet.titles.iter().any(|title| title == "Himanshu - Nov"));
    }

    #[test]
    fn a_new_associate_copies_the_current_users_previous_tab() {
        let mut sheet = FakeSheet::new(&["Sanket - Oct"]);
        let created = ensure_work_month_tabs(&mut sheet, "Priya", november()).unwrap();
        assert_eq!(created, vec!["Sanket - Nov", "Priya - Nov"]);
        assert!(sheet.calls.iter().any(|(source, title, _)| {
            source == "Sanket - Oct" && title == "Priya - Nov"
        }));
    }

    #[test]
    fn two_am_on_the_first_still_uses_the_previous_work_month() {
        let work_date = work_date_for(
            NaiveDate::from_ymd_opt(2026, 11, 1).unwrap(),
            NaiveTime::from_hms_opt(2, 0, 0).unwrap(),
        );
        assert_eq!(work_date, NaiveDate::from_ymd_opt(2026, 10, 31).unwrap());
        let mut sheet = FakeSheet::new(&["Sanket - Oct", "Himanshu - Oct"]);
        let created = ensure_work_month_tabs(&mut sheet, "Sanket", work_date).unwrap();
        assert!(created.is_empty());
        assert!(sheet.calls.is_empty());
        let morning = work_date_for(
            NaiveDate::from_ymd_opt(2026, 11, 1).unwrap(),
            NaiveTime::from_hms_opt(6, 0, 0).unwrap(),
        );
        let created = ensure_work_month_tabs(&mut sheet, "Sanket", morning).unwrap();
        assert_eq!(created, vec!["Sanket - Nov", "Himanshu - Nov"]);
    }

    #[test]
    fn december_rolls_into_january_of_the_next_year() {
        let january = NaiveDate::from_ymd_opt(2027, 1, 4).unwrap();
        let mut sheet = FakeSheet::new(&["Sanket - Dec", "Himanshu - Dec"]);
        let created = ensure_work_month_tabs(&mut sheet, "Sanket", january).unwrap();
        assert_eq!(created, vec!["Sanket - Jan 2027", "Himanshu - Jan 2027"]);
        assert_eq!(
            sheet.calls[0].0.as_str(),
            "Sanket - Dec"
        );
    }

    #[test]
    fn a_failed_create_leaves_the_queue_intact() {
        let db = Database::open_in_memory().unwrap();
        db.set_associate_name("Sanket").unwrap();
        let clock = FixedClock {
            now: Utc.with_ymd_and_hms(2026, 11, 2, 16, 0, 0).unwrap(),
            today: november(),
        };
        let tracker = Tracker::new(db, clock);
        let SaveOutcome::Saved(_) = tracker
            .save_tasks(
                &[TaskInput {
                    subject_line: "Multicultural Flight".into(),
                    platform: "DV360".into(),
                    minutes: "10".into(),
                    task_type: "QA".into(),
                    notes: String::new(),
                    eod_only: false,
                }],
                false,
            )
            .unwrap()
        else {
            panic!("saved");
        };
        assert_eq!(tracker.database().queued_count().unwrap(), 1);
        let mut sheet = FakeSheet::new(&["Sanket - Oct"]);
        sheet.fail = Some("Sanket - Nov".into());
        let changed = sync_after_month_tabs(
            tracker.database(),
            &mut sheet,
            "Sanket",
            november(),
            clock.now,
        )
        .unwrap();
        assert!(changed);
        assert_eq!(tracker.database().queued_count().unwrap(), 1);
        assert_eq!(sheet.writes, 0);
        let notice = tracker.database().sync_notice().unwrap().unwrap();
        assert!(notice.contains("Sanket - Nov could not be created."));
        assert!(notice.contains("These entries stay queued."));
        assert!(!notice.contains('\n'));
        let entry = tracker.history(november()).unwrap();
        assert_eq!(entry[0].sync_status, SyncStatus::Queued);
    }
}
