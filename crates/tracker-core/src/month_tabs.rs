use std::time::{Duration, Instant};

use chrono::{Datelike, NaiveDate};

use crate::error::{is_sheet_quota, Error, GOOGLE_UNREACHABLE};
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

/// How often a failed month-tab read may call Google again.
const MONTH_TAB_RETRY: Duration = Duration::from_secs(60);

/// One sheet-tab read per check. A successful check is kept for the work month.
#[derive(Debug, Default)]
pub struct MonthTabGate {
    ready: Option<(String, i32, u32)>,
    retry_at: Option<Instant>,
}

/// Whether this sync pass should list sheet tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MonthTabCheck {
    /// Tabs for this associate and work month were already confirmed.
    Ready,
    /// The last check failed recently. Do not call Google yet.
    Waiting,
    /// List the tabs once and create any that are missing.
    Check,
}

impl MonthTabGate {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn begin(&self, associate: &str, work_date: NaiveDate, now: Instant) -> MonthTabCheck {
        if self.ready.as_ref() == Some(&month_key(associate, work_date)) {
            return MonthTabCheck::Ready;
        }
        if self.retry_at.is_some_and(|at| now < at) {
            return MonthTabCheck::Waiting;
        }
        MonthTabCheck::Check
    }

    pub fn record(
        &mut self,
        associate: &str,
        work_date: NaiveDate,
        notice: Option<&str>,
        now: Instant,
    ) {
        if notice.is_some_and(is_month_tab_notice) {
            self.ready = None;
            self.retry_at = Some(now + MONTH_TAB_RETRY);
            return;
        }
        if notice.is_some_and(is_connection_notice) {
            self.ready = None;
            self.retry_at = None;
            return;
        }
        self.ready = Some(month_key(associate, work_date));
        self.retry_at = None;
    }
}

fn month_key(associate: &str, work_date: NaiveDate) -> (String, i32, u32) {
    (
        associate.trim().to_ascii_lowercase(),
        work_date.year(),
        work_date.month(),
    )
}

/// Create missing tabs for the work month. Existing tabs are not opened for writing.
///
/// The tab list is read once. `Ok` lists only tabs this call created. A hard failure
/// leaves every saved task queued.
pub fn ensure_work_month_tabs(
    sheet: &mut impl SheetPort,
    current_user: &str,
    work_date: NaiveDate,
) -> Result<Vec<String>, Error> {
    let previous = previous_month(work_date);
    let mut titles = sheet.tab_titles().map_err(check_error)?;
    let names = associate_names(&titles, current_user, previous);
    let mut created = Vec::new();
    for name in names {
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
        if find_associate_tab(&titles, &name, work_date).is_some() {
            continue;
        }
        let index = next_tab_index(&titles, previous, work_date);
        match sheet.duplicate_month_tab_at(&source, &new_title, Some(index)) {
            Ok(()) => {
                eprintln!("Created month tab {new_title}");
                let at = index.min(titles.len());
                titles.insert(at, new_title.clone());
                created.push(new_title);
            }
            Err(error) if already_exists(&error) => {
                if !titles.iter().any(|title| title == &new_title) {
                    titles.push(new_title);
                }
            }
            Err(error) => return Err(tab_error(&new_title, &error)),
        }
    }
    if let Some(title) = find_associate_tab(&titles, current_user, work_date) {
        if let Err(error) = sheet.collapse_duplicate_entry_ids(title) {
            if is_sheet_quota(&error.to_string()) {
                return Err(error);
            }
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
    let reported = outcomes.iter().any(|item| item.notice().is_some());
    if !reported {
        if let Some(notice) = db.sync_notice()? {
            if is_connection_notice(&notice) || is_month_tab_notice(&notice) {
                db.set_sync_notice(None)?;
            }
        }
    }
    Ok(!outcomes.is_empty())
}

fn associate_names(titles: &[String], current_user: &str, previous: NaiveDate) -> Vec<String> {
    let mut names = Vec::new();
    for title in titles {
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
    names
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
    if is_connection_notice(&text) {
        return Error::Sheet(GOOGLE_UNREACHABLE.into());
    }
    let detail = first_line(&text);
    Error::Sheet(format!(
        "Month tabs could not be checked. {detail} These entries stay queued."
    ))
}

fn is_month_tab_notice(text: &str) -> bool {
    text.contains("Month tabs could not be checked")
        || (text.contains("could not be created") && text.contains("These entries stay queued"))
}

fn is_connection_notice(text: &str) -> bool {
    text.contains("Google could not be reached")
        || text.contains("sign-in request did not complete")
        || text.contains("sign-in response could not be read")
        || text.contains("sheet could not be read")
        || text.contains("sheet response could not be read")
        || text.contains("sheet connection could not be opened")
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
    use crate::clock::{work_date_for, FixedClock};
    use crate::model::SyncStatus;
    use crate::outcome::SaveOutcome;
    use crate::sheet::{RowTemplate, SheetCell};
    use crate::sync::SheetPort;
    use crate::validation::TaskInput;
    use crate::Tracker;
    use chrono::{NaiveTime, TimeZone, Utc};

    struct FakeSheet {
        titles: Vec<String>,
        calls: Vec<(String, String, Option<usize>)>,
        race: Vec<String>,
        fail: Option<String>,
        list_error: Option<String>,
        writes: usize,
        lists: usize,
    }

    impl FakeSheet {
        fn new(titles: &[&str]) -> Self {
            Self {
                titles: titles.iter().map(|title| (*title).to_string()).collect(),
                calls: Vec::new(),
                race: Vec::new(),
                fail: None,
                list_error: None,
                writes: 0,
                lists: 0,
            }
        }
    }

    impl SheetPort for FakeSheet {
        fn tab_titles(&mut self) -> Result<Vec<String>, Error> {
            self.lists += 1;
            if let Some(message) = self.list_error.clone() {
                return Err(Error::Sheet(message));
            }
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
        assert_eq!(sheet.lists, 1);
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
        assert_eq!(sheet.lists, 1);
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

    #[test]
    fn a_google_connection_failure_is_not_a_month_tab_error_and_clears_when_the_check_works() {
        let db = crate::Database::open_in_memory().unwrap();
        db.set_associate_name("Sanket").unwrap();
        let mut sheet = FakeSheet::new(&["Sanket - Oct"]);
        sheet.list_error = Some("The Google sign-in request did not complete.".into());
        let changed = sync_after_month_tabs(
            &db,
            &mut sheet,
            "Sanket",
            november(),
            Utc.with_ymd_and_hms(2026, 11, 2, 16, 0, 0).unwrap(),
        )
        .unwrap();
        assert!(changed);
        let notice = db.sync_notice().unwrap().unwrap();
        assert_eq!(notice, GOOGLE_UNREACHABLE);
        assert!(!notice.contains("Month tabs"));
        assert!(!notice.contains("sign-in"));
        assert_eq!(db.queued_count().unwrap(), 0);
        sheet.list_error = None;
        sheet.titles = vec!["Sanket - Nov".into()];
        let changed = sync_after_month_tabs(
            &db,
            &mut sheet,
            "Sanket",
            november(),
            Utc.with_ymd_and_hms(2026, 11, 2, 16, 1, 0).unwrap(),
        )
        .unwrap();
        assert!(!changed);
        assert!(db.sync_notice().unwrap().is_none());
    }

    #[test]
    fn a_quota_failure_keeps_the_queue_and_clears_after_one_later_check() {
        let db = Database::open_in_memory().unwrap();
        db.set_associate_name("Sanket").unwrap();
        let mut sheet = FakeSheet::new(&["Sanket - Oct"]);
        sheet.list_error = Some(
            "Quota exceeded for quota metric 'Read requests' and limit 'Read requests per minute per user' of service 'sheets.googleapis.com'."
                .into(),
        );
        let changed = sync_after_month_tabs(
            &db,
            &mut sheet,
            "Sanket",
            november(),
            Utc.with_ymd_and_hms(2026, 11, 2, 16, 0, 0).unwrap(),
        )
        .unwrap();
        assert!(changed);
        assert_eq!(db.queued_count().unwrap(), 0);
        assert_eq!(sheet.writes, 0);
        let notice = db.sync_notice().unwrap().unwrap();
        assert!(notice.contains("Month tabs could not be checked."));
        assert!(notice.contains("Quota exceeded"));
        assert!(notice.contains("These entries stay queued."));
        sheet.list_error = None;
        sheet.titles = vec!["Sanket - Nov".into()];
        let changed = sync_after_month_tabs(
            &db,
            &mut sheet,
            "Sanket",
            november(),
            Utc.with_ymd_and_hms(2026, 11, 2, 16, 1, 0).unwrap(),
        )
        .unwrap();
        assert!(!changed);
        assert!(db.sync_notice().unwrap().is_none());
        assert_eq!(sheet.lists, 2);
    }

    #[test]
    fn a_confirmed_month_is_not_listed_again_until_the_wait_ends() {
        let mut gate = MonthTabGate::new();
        let now = Instant::now();
        assert_eq!(gate.begin("Sanket", november(), now), MonthTabCheck::Check);
        gate.record("Sanket", november(), None, now);
        assert_eq!(gate.begin("Sanket", november(), now), MonthTabCheck::Ready);
        let december = NaiveDate::from_ymd_opt(2026, 12, 2).unwrap();
        assert_eq!(gate.begin("Sanket", december, now), MonthTabCheck::Check);
        let quota = "Month tabs could not be checked. Quota exceeded. These entries stay queued.";
        gate.record("Sanket", december, Some(quota), now);
        assert_eq!(
            gate.begin("Sanket", december, now + Duration::from_secs(30)),
            MonthTabCheck::Waiting
        );
        assert_eq!(
            gate.begin("Sanket", december, now + Duration::from_secs(60)),
            MonthTabCheck::Check
        );
    }
}
