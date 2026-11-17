use std::fs;

use chrono::{NaiveDate, NaiveTime, TimeZone, Utc};

use crate::auth::{sample_service_account_key, Credentials, MemorySecretStore, SetupGap};
use crate::clock::{work_date_for, FixedClock};
use crate::db::{Database, PendingWrite};
use crate::format_sheet_date;
use crate::model::{Platform, SyncStatus, TaskType, COMPLETED_STATUS};
use crate::outcome::{EditOutcome, SaveOutcome};
use crate::validation::{validate_task, EditInput, Field, TaskInput};
use crate::{Error, Tracker};

const LINK: &str = "https://docs.google.com/spreadsheets/d/1aMmpasd-bkrd7Clrtd5hHcbTkIqnOcDj1QY_N0p5PTI/edit?usp=sharing";

fn clock_at(hour: u32, minute: u32) -> FixedClock {
    FixedClock {
        now: Utc.with_ymd_and_hms(2026, 10, 19, hour, minute, 0).unwrap(),
        today: NaiveDate::from_ymd_opt(2026, 10, 19).unwrap(),
    }
}

fn open_tracker() -> Tracker<FixedClock> {
    let db = Database::open_in_memory().unwrap();
    db.set_associate_name("Sanket ").unwrap();
    Tracker::new(db, clock_at(12, 0))
}

fn task(subject: &str, minutes: &str) -> TaskInput {
    TaskInput {
        subject_line: subject.to_string(),
        platform: "Facebook".to_string(),
        minutes: minutes.to_string(),
        task_type: "QA".to_string(),
        notes: String::new(),
        eod_only: false,
    }
}

fn edit(subject: &str, platform: &str, minutes: &str, task_type: &str) -> EditInput {
    EditInput {
        subject_line: subject.to_string(),
        platform: platform.to_string(),
        minutes: minutes.to_string(),
        task_type: task_type.to_string(),
        notes: String::new(),
        work_date: "10-19-2026".to_string(),
        eod_only: false,
    }
}

#[test]
fn local_save_queues_one_row_and_does_not_wait_on_a_network() {
    let tracker = open_tracker();
    let saved = tracker
        .save_tasks(&[task("Campaign_A", "30")], false)
        .unwrap();
    let SaveOutcome::Saved(entries) = saved else {
        panic!("expected a local save");
    };
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].sync_status, SyncStatus::Queued);
    assert_eq!(entries[0].sheet_row_number, None);
    assert_eq!(entries[0].status, COMPLETED_STATUS);
    assert_eq!(entries[0].associate, "Sanket");
    assert_eq!(
        entries[0].work_date,
        NaiveDate::from_ymd_opt(2026, 10, 19).unwrap()
    );
    assert_eq!(entries[0].save_order, 1);
    assert!(entries[0].pre_edit.is_none());

    let pending = tracker
        .database()
        .pending_writes(clock_at(12, 0).now)
        .unwrap();
    assert!(matches!(pending.as_slice(), [PendingWrite::Create(_)]));
    assert_eq!(
        tracker
            .day_summary(entries[0].work_date)
            .unwrap()
            .total_minutes,
        30
    );
}

#[test]
fn missing_associate_blocks_the_save() {
    let db = Database::open_in_memory().unwrap();
    let tracker = Tracker::new(db, clock_at(12, 0));
    let error = tracker
        .save_tasks(&[task("Campaign_A", "30")], false)
        .unwrap_err();
    assert!(matches!(error, Error::MissingAssociate));
}

#[test]
fn an_invalid_batch_writes_nothing() {
    let tracker = open_tracker();
    let mut second = task("Campaign_B", "");
    second.task_type = String::new();
    let error = tracker
        .save_tasks(&[task("Campaign_A", "15"), second], true)
        .unwrap_err();
    let Error::Validation(failure) = error else {
        panic!("expected validation");
    };
    assert_eq!(failure.errors[0].task_index, 1);
    assert!(failure
        .errors
        .iter()
        .any(|item| item.field == Field::Minutes));
    assert!(failure
        .errors
        .iter()
        .any(|item| item.field == Field::TaskType));
    assert_eq!(
        tracker
            .database()
            .daily_total_minutes("Sanket ", clock_at(12, 0).today)
            .unwrap(),
        0
    );
}

#[test]
fn sliding_limit_warns_at_seven_hours_and_saves_past_nine() {
    let tracker = open_tracker();
    assert!(matches!(
        tracker
            .save_tasks(&[task("Already", "400")], false)
            .unwrap(),
        SaveOutcome::Saved(_)
    ));

    let normal = tracker
        .save_tasks(&[task("Still fine", "19")], false)
        .unwrap();
    assert!(matches!(normal, SaveOutcome::Saved(_)));

    let warning = tracker.save_tasks(&[task("Near", "1")], false).unwrap();
    let SaveOutcome::NeedsConfirmation(limit) = warning else {
        panic!("420 should warn");
    };
    assert_eq!(limit.projected_total, 420);
    assert_eq!(limit.remaining_minutes, 120);
    assert_eq!(
        tracker
            .database()
            .daily_total_minutes("Sanket ", clock_at(12, 0).today)
            .unwrap(),
        419
    );

    let confirmed = tracker.save_tasks(&[task("Near", "1")], true).unwrap();
    assert!(matches!(confirmed, SaveOutcome::Saved(_)));

    let tracker = open_tracker();
    assert!(matches!(
        tracker.save_tasks(&[task("Base", "500")], true).unwrap(),
        SaveOutcome::Saved(_)
    ));
    let saved = tracker.save_tasks(&[task("Too much", "41")], false).unwrap();
    let SaveOutcome::Saved(_) = saved else {
        panic!("541 should save and stay visible as over nine hours");
    };
    assert_eq!(tracker.day_summary(clock_at(12, 0).today).unwrap().total_minutes, 541);
    assert_eq!(
        tracker.day_summary(clock_at(12, 0).today).unwrap().band.headline(),
        Some("9-hour limit exceeded")
    );
    assert_eq!(tracker.history(clock_at(12, 0).today).unwrap().len(), 2);
}

#[test]
fn editing_minutes_uses_the_same_limit() {
    let tracker = open_tracker();
    let SaveOutcome::Saved(entries) = tracker
        .save_tasks(&[task("Campaign_A", "500")], true)
        .unwrap()
    else {
        panic!("saved");
    };
    let raised = tracker
        .edit_entry(
            &entries[0].entry_id,
            &edit("Campaign_A", "Facebook", "541", "QA"),
            false,
        )
        .unwrap();
    let EditOutcome::Saved(raised) = raised else {
        panic!("an edit past nine hours should save");
    };
    assert_eq!(raised.minutes, 541);
    assert_eq!(raised.sync_status, SyncStatus::Queued);

    let warned = tracker
        .edit_entry(
            &entries[0].entry_id,
            &edit("Campaign_A", "Facebook", "520", "QA"),
            false,
        )
        .unwrap();
    assert!(matches!(warned, EditOutcome::NeedsConfirmation(_)));

    let saved = tracker
        .edit_entry(
            &entries[0].entry_id,
            &edit("Campaign_A", "DV360", "520", "Trafficking"),
            true,
        )
        .unwrap();
    let EditOutcome::Saved(entry) = saved else {
        panic!("edit should save");
    };
    assert_eq!(entry.minutes, 520);
    assert_eq!(entry.platform, Some(Platform::Dv360));
    assert_eq!(entry.task_type, Some(TaskType::Trafficking));
    assert_eq!(entry.sync_status, SyncStatus::Queued);
}

#[test]
fn a_day_already_over_nine_hours_still_accepts_more_work() {
    let db = Database::open_in_memory().unwrap();
    let today = clock_at(12, 0).today;
    let now = clock_at(12, 0).now;
    let seeded = validate_task(&task("Legacy", "600")).unwrap();
    let entry = db.insert_for_test("Sanket ", today, now, &seeded).unwrap();
    let tracker = Tracker::new(db, clock_at(12, 0));
    tracker.set_associate_name("Sanket ").unwrap();

    let unchanged = tracker
        .edit_entry(
            &entry.entry_id,
            &edit("Legacy renamed", "Facebook", "600", "QA"),
            false,
        )
        .unwrap();
    assert!(matches!(unchanged, EditOutcome::Saved(_)));

    let added = tracker.save_tasks(&[task("More", "1")], false).unwrap();
    assert!(matches!(added, SaveOutcome::Saved(_)));
    assert_eq!(tracker.day_summary(today).unwrap().total_minutes, 601);
    assert_eq!(
        tracker.day_summary(today).unwrap().band.headline(),
        Some("9-hour limit exceeded")
    );
}

#[test]
fn retries_follow_the_backoff_and_never_drop_the_entry() {
    let tracker = open_tracker();
    let SaveOutcome::Saved(entries) = tracker
        .save_tasks(&[task("Campaign_A", "15")], false)
        .unwrap()
    else {
        panic!("saved");
    };
    let id = &entries[0].entry_id;
    let db = tracker.database();
    let start = clock_at(12, 0).now;

    db.record_sync_failure(id, start).unwrap();
    let after_first = db.get_entry(id).unwrap().unwrap();
    assert_eq!(after_first.retry_count, 1);
    assert_eq!(after_first.sync_status, SyncStatus::Queued);
    assert!(db.pending_writes(start).unwrap().is_empty());
    assert_eq!(
        db.pending_writes(start + chrono::Duration::seconds(30))
            .unwrap()
            .len(),
        1
    );

    db.record_sync_failure(id, start + chrono::Duration::seconds(30))
        .unwrap();
    let after_second = db.get_entry(id).unwrap().unwrap();
    assert_eq!(after_second.retry_count, 2);
    assert_eq!(
        after_second.next_retry_at,
        Some(start + chrono::Duration::seconds(30 + 120))
    );

    db.record_sync_failure(id, start + chrono::Duration::seconds(150))
        .unwrap();
    let after_third = db.get_entry(id).unwrap().unwrap();
    assert_eq!(after_third.retry_count, 3);
    assert_eq!(
        after_third.next_retry_at,
        Some(start + chrono::Duration::seconds(150 + 600))
    );
    assert_eq!(
        db.daily_total_minutes("Sanket ", clock_at(12, 0).today)
            .unwrap(),
        15
    );
    assert_eq!(
        db.entries_on_date("Sanket ", clock_at(12, 0).today)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn the_queue_flushes_in_save_order_and_an_edit_waits_for_its_create() {
    let tracker = open_tracker();
    let SaveOutcome::Saved(first) = tracker
        .save_tasks(&[task("First", "10"), task("Second", "20")], false)
        .unwrap()
    else {
        panic!("saved");
    };
    assert!(first[0].save_order < first[1].save_order);

    let edited = tracker
        .edit_entry(
            &first[1].entry_id,
            &edit("Second edited", "CM360", "25", "Reporting"),
            false,
        )
        .unwrap();
    let EditOutcome::Saved(second) = edited else {
        panic!("in-place edit");
    };
    assert!(second.pre_edit.is_none());
    assert_eq!(second.subject_line, "Second edited");
    assert_eq!(second.save_order, first[1].save_order);
    assert_eq!(
        tracker
            .database()
            .entries_on_date("Sanket ", clock_at(12, 0).today)
            .unwrap()
            .len(),
        2
    );

    let pending = tracker
        .database()
        .pending_writes(clock_at(12, 0).now)
        .unwrap();
    match pending.as_slice() {
        [PendingWrite::Create(a), PendingWrite::Create(b)] => {
            assert_eq!(a.subject_line, "First");
            assert_eq!(b.subject_line, "Second edited");
            assert!(a.save_order < b.save_order);
        }
        other => panic!("unexpected queue: {other:?}"),
    }
}

#[test]
fn a_synced_edit_keeps_the_original_pre_edit_values() {
    let tracker = open_tracker();
    let SaveOutcome::Saved(entries) = tracker
        .save_tasks(&[task("Campaign_A", "30")], false)
        .unwrap()
    else {
        panic!("saved");
    };
    let id = &entries[0].entry_id;
    tracker.database().mark_synced(id, 12).unwrap();

    assert!(matches!(
        tracker
            .edit_entry(id, &edit("Campaign_B", "DV360", "40", "Trafficking"), false)
            .unwrap(),
        EditOutcome::Saved(_)
    ));
    assert!(matches!(
        tracker
            .edit_entry(id, &edit("Campaign_C", "CM360", "45", "QA"), false)
            .unwrap(),
        EditOutcome::Saved(_)
    ));
    let entry = tracker.database().get_entry(id).unwrap().unwrap();
    let pre = entry.pre_edit.expect("pre-edit");
    assert_eq!(pre.subject_line, "Campaign_A");
    assert_eq!(pre.platform, Platform::Facebook);
    assert_eq!(pre.task_type, TaskType::Qa);
    assert_eq!(pre.minutes, 30);
    assert_eq!(entry.subject_line, "Campaign_C");
    assert_eq!(entry.minutes, 45);
    assert_eq!(entry.sheet_row_number, Some(12));
    assert_eq!(entry.sync_status, SyncStatus::Queued);
    assert!(matches!(
        tracker
            .database()
            .pending_writes(clock_at(12, 0).now)
            .unwrap()
            .as_slice(),
        [PendingWrite::Update(_)]
    ));

    tracker.database().mark_needs_review(id).unwrap();
    let held = tracker.database().get_entry(id).unwrap().unwrap();
    assert_eq!(held.sync_status, SyncStatus::NeedsReview);
    assert_eq!(held.subject_line, "Campaign_C");
    assert!(held.pre_edit.is_some());
    assert!(tracker
        .database()
        .pending_writes(clock_at(12, 0).now)
        .unwrap()
        .is_empty());
}

#[test]
fn an_in_place_edit_after_failures_is_ready_immediately_and_keeps_the_retry_count() {
    let tracker = open_tracker();
    let SaveOutcome::Saved(entries) = tracker
        .save_tasks(&[task("Campaign_A", "10")], false)
        .unwrap()
    else {
        panic!("saved");
    };
    let id = &entries[0].entry_id;
    let start = clock_at(12, 0).now;
    tracker.database().record_sync_failure(id, start).unwrap();
    tracker
        .database()
        .record_sync_failure(id, start + chrono::Duration::seconds(30))
        .unwrap();
    assert!(matches!(
        tracker
            .edit_entry(id, &edit("Campaign_A", "Facebook", "12", "QA"), false)
            .unwrap(),
        EditOutcome::Saved(_)
    ));
    let entry = tracker.database().get_entry(id).unwrap().unwrap();
    assert_eq!(entry.retry_count, 2);
    assert_eq!(entry.next_retry_at, None);
    assert_eq!(entry.minutes, 12);
    assert_eq!(tracker.database().pending_writes(start).unwrap().len(), 1);
}

#[test]
fn a_queued_entry_survives_reopening_the_database() {
    let dir = std::env::temp_dir().join(format!("adops-db-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("tracker.db");
    let id = {
        let db = Database::open(&path).unwrap();
        let tracker = Tracker::new(db, clock_at(23, 30));
        tracker.set_associate_name("Sanket ").unwrap();
        let SaveOutcome::Saved(entries) = tracker
            .save_tasks(&[task("Night shift", "45")], false)
            .unwrap()
        else {
            panic!("saved");
        };
        tracker
            .database()
            .record_sync_failure(&entries[0].entry_id, clock_at(23, 30).now)
            .unwrap();
        entries[0].entry_id.clone()
    };
    let db = Database::open(&path).unwrap();
    let entry = db.get_entry(&id).unwrap().unwrap();
    assert_eq!(entry.subject_line, "Night shift");
    assert_eq!(entry.sync_status, SyncStatus::Queued);
    assert_eq!(entry.retry_count, 1);
    assert_eq!(
        entry.work_date,
        NaiveDate::from_ymd_opt(2026, 10, 19).unwrap()
    );
    drop(db);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_service_account_key_is_not_stored_in_sqlite() {
    let dir = std::env::temp_dir().join(format!("adops-secret-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("tracker.db");
    let marker = "PRIVATE_KEY_MATERIAL_SHOULD_NOT_LEAK";
    {
        let db = Database::open(&path).unwrap();
        let mut credentials = Credentials::new(db.clone(), MemorySecretStore::new());
        credentials
            .save_connection("ops@company.com", LINK)
            .unwrap();
        credentials
            .store_key(&sample_service_account_key(marker))
            .unwrap();
        let tracker = Tracker::new(db, clock_at(12, 0));
        tracker.set_associate_name("Sanket ").unwrap();
        assert!(matches!(
            tracker
                .save_tasks(&[task("Campaign_A", "5")], false)
                .unwrap(),
            SaveOutcome::Saved(_)
        ));
        assert!(credentials.readiness().unwrap().ready);
        assert!(!credentials
            .readiness()
            .unwrap()
            .gaps
            .contains(&SetupGap::Key));
    }
    for entry in fs::read_dir(&dir).unwrap() {
        let file = entry.unwrap().path();
        if file.is_file() {
            let bytes = fs::read(&file).unwrap();
            assert!(
                !bytes
                    .windows(marker.len())
                    .any(|window| window == marker.as_bytes()),
                "key material found in {}",
                file.display()
            );
        }
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn associate_totals_ignore_surrounding_spaces() {
    let tracker = open_tracker();
    assert!(matches!(
        tracker
            .save_tasks(&[task("Campaign_A", "10")], false)
            .unwrap(),
        SaveOutcome::Saved(_)
    ));
    let day = clock_at(12, 0).today;
    assert_eq!(
        tracker
            .database()
            .daily_total_minutes("Sanket", day)
            .unwrap(),
        10
    );
    assert_eq!(
        tracker
            .database()
            .daily_total_minutes("sanket ", day)
            .unwrap(),
        10
    );
}

#[test]
fn subject_lines_with_quotes_round_trip() {
    let tracker = open_tracker();
    let subject = r#"Campaign "Q4" It's live"#;
    let SaveOutcome::Saved(entries) = tracker.save_tasks(&[task(subject, "8")], false).unwrap()
    else {
        panic!("saved");
    };
    assert_eq!(entries[0].subject_line, subject);
}

#[test]
fn notes_stay_independent_of_platform() {
    let tracker = open_tracker();
    let mut input = task("Campaign_A", "8");
    input.notes = "Meta".to_string();
    input.platform = "Facebook".to_string();
    let SaveOutcome::Saved(entries) = tracker.save_tasks(&[input], false).unwrap() else {
        panic!("saved");
    };
    assert_eq!(entries[0].platform.unwrap().as_str(), "Facebook");
    assert_eq!(entries[0].notes.as_deref(), Some("Meta"));
}

#[test]
fn history_is_ordered_by_save_time_for_that_associate_and_date() {
    let tracker = open_tracker();
    assert!(matches!(
        tracker
            .save_tasks(&[task("One", "5"), task("Two", "6")], false)
            .unwrap(),
        SaveOutcome::Saved(_)
    ));
    let day = clock_at(12, 0).today;
    let history = tracker.history(day).unwrap();
    assert_eq!(history.len(), 2);
    assert!(history[0].save_order < history[1].save_order);
    assert_eq!(tracker.history(day.succ_opt().unwrap()).unwrap().len(), 0);
}

fn tracker_on(db: &Database, day: NaiveDate) -> Tracker<FixedClock> {
    Tracker::new(
        db.clone(),
        FixedClock {
            now: Utc.with_ymd_and_hms(2026, 10, 26, 16, 0, 0).unwrap(),
            today: day,
        },
    )
}

fn date(year: i32, month: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(year, month, day).unwrap()
}

#[test]
fn history_opens_on_one_work_day_and_hides_the_other_days() {
    let db = Database::open_in_memory().unwrap();
    db.set_associate_name("Sanket").unwrap();
    let monday = date(2026, 10, 26);
    let tuesday = date(2026, 10, 27);
    assert!(matches!(
        tracker_on(&db, monday).save_tasks(&[task("Monday task", "15")], false),
        Ok(SaveOutcome::Saved(_))
    ));
    let today = tracker_on(&db, tuesday);
    assert!(matches!(
        today.save_tasks(&[task("Tuesday task", "20")], false),
        Ok(SaveOutcome::Saved(_))
    ));

    assert_eq!(today.current_work_date(), tuesday);
    let opened = today.history_day(today.current_work_date()).unwrap();
    assert_eq!(opened.entries.len(), 1);
    assert_eq!(opened.entries[0].subject_line, "Tuesday task");
    assert_eq!(format_sheet_date(opened.work_date), "10-27-2026");
}

#[test]
fn history_keeps_a_one_am_entry_on_the_previous_work_day() {
    let db = Database::open_in_memory().unwrap();
    db.set_associate_name("Sanket").unwrap();
    let calendar = date(2026, 10, 27);
    let before_six = work_date_for(calendar, NaiveTime::from_hms_opt(1, 0, 0).unwrap());
    let at_six = work_date_for(calendar, NaiveTime::from_hms_opt(6, 0, 0).unwrap());
    assert_eq!(before_six, date(2026, 10, 26));
    assert_eq!(at_six, calendar);

    assert!(matches!(
        tracker_on(&db, before_six).save_tasks(&[task("After midnight", "10")], false),
        Ok(SaveOutcome::Saved(_))
    ));
    let morning = tracker_on(&db, at_six);
    let previous = morning.history_day(before_six).unwrap();
    let current = morning.history_day(at_six).unwrap();
    assert_eq!(previous.entries.len(), 1);
    assert_eq!(previous.entries[0].subject_line, "After midnight");
    assert_eq!(format_sheet_date(previous.work_date), "10-26-2026");
    assert!(current.entries.is_empty());
}

#[test]
fn history_switches_between_work_days() {
    let db = Database::open_in_memory().unwrap();
    db.set_associate_name("Sanket").unwrap();
    let monday = date(2026, 10, 26);
    let tuesday = date(2026, 10, 27);
    assert!(matches!(
        tracker_on(&db, monday).save_tasks(&[task("Monday task", "15")], false),
        Ok(SaveOutcome::Saved(_))
    ));
    let tracker = tracker_on(&db, tuesday);
    assert!(matches!(
        tracker.save_tasks(&[task("Tuesday task", "20")], false),
        Ok(SaveOutcome::Saved(_))
    ));

    let first = tracker.history_day(monday).unwrap();
    let second = tracker.history_day(tuesday).unwrap();
    assert_eq!(first.entries[0].subject_line, "Monday task");
    assert_eq!(format_sheet_date(first.work_date), "10-26-2026");
    assert_eq!(second.entries[0].subject_line, "Tuesday task");
    assert_eq!(format_sheet_date(second.work_date), "10-27-2026");
}

#[test]
fn history_for_an_empty_day_has_no_entries_and_no_minutes() {
    let tracker = open_tracker();
    assert!(matches!(
        tracker.save_tasks(&[task("Logged", "12")], false),
        Ok(SaveOutcome::Saved(_))
    ));
    let empty = date(2026, 10, 18);
    let day = tracker.history_day(empty).unwrap();
    assert!(day.entries.is_empty());
    assert_eq!(day.total_minutes, 0);
    assert_eq!(format_sheet_date(day.work_date), "10-18-2026");
}

#[test]
fn history_total_counts_only_the_selected_work_day() {
    let db = Database::open_in_memory().unwrap();
    db.set_associate_name("Sanket").unwrap();
    let monday = date(2026, 10, 26);
    let tuesday = date(2026, 10, 27);
    assert!(matches!(
        tracker_on(&db, monday).save_tasks(&[task("First", "40"), task("Second", "30")], false),
        Ok(SaveOutcome::Saved(_))
    ));
    let tracker = tracker_on(&db, tuesday);
    assert!(matches!(
        tracker.save_tasks(&[task("Other day", "15")], false),
        Ok(SaveOutcome::Saved(_))
    ));

    let day = tracker.history_day(monday).unwrap();
    assert_eq!(day.entries.len(), 2);
    assert_eq!(day.total_minutes, 70);
    assert_eq!(tracker.history_day(tuesday).unwrap().total_minutes, 15);
}

#[test]
fn an_eod_summary_saves_without_platform_minutes_or_task_type() {
    let tracker = open_tracker();
    let mut summary = task("Wrapped the QA notes", "");
    summary.platform.clear();
    summary.task_type.clear();
    summary.eod_only = true;
    let SaveOutcome::Saved(entries) = tracker.save_tasks(&[summary], false).unwrap() else {
        panic!("eod summary should save");
    };
    assert!(entries[0].eod_only);
    assert_eq!(entries[0].minutes, 0);
    assert_eq!(entries[0].platform, None);
    assert_eq!(entries[0].task_type, None);
    assert_eq!(
        tracker.day_summary(clock_at(12, 0).today).unwrap().total_minutes,
        0
    );

    let SaveOutcome::Saved(timed) = tracker.save_tasks(&[task("Campaign_A", "30")], false).unwrap()
    else {
        panic!("timed task should save");
    };
    assert_eq!(
        tracker.day_summary(clock_at(12, 0).today).unwrap().total_minutes,
        30
    );
    let mut turned = edit("Campaign_A", "", "", "");
    turned.eod_only = true;
    let EditOutcome::Saved(entry) = tracker
        .edit_entry(&timed[0].entry_id, &turned, false)
        .unwrap()
    else {
        panic!("switching to eod should save");
    };
    assert!(entry.eod_only);
    assert_eq!(entry.minutes, 0);
    assert_eq!(
        tracker.day_summary(clock_at(12, 0).today).unwrap().total_minutes,
        0
    );

    let mut back = edit("Campaign_A", "", "", "");
    assert!(matches!(
        tracker.edit_entry(&entry.entry_id, &back, false),
        Err(Error::Validation(_))
    ));
    back.platform = "Facebook".to_string();
    back.minutes = "20".to_string();
    back.task_type = "QA".to_string();
    let EditOutcome::Saved(restored) = tracker.edit_entry(&entry.entry_id, &back, false).unwrap()
    else {
        panic!("a timed task still needs platform, minutes, and task type");
    };
    assert!(!restored.eod_only);
    assert_eq!(restored.minutes, 20);
    assert_eq!(
        tracker.day_summary(clock_at(12, 0).today).unwrap().total_minutes,
        20
    );
}
