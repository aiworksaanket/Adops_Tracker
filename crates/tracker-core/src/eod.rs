use chrono::{Datelike, NaiveDate};

use crate::model::{Entry, Platform, SyncStatus, TaskType};

const INTRO: &str = "Hi Team,\n\nPlease find today\u{2019}s updates below:";

/// Subject and body for the current work day. Nothing here is sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EodDraft {
    pub subject: String,
    pub body: String,
    /// Shown in the preview when an included entry is not on the sheet yet.
    pub notice: Option<String>,
}

pub fn eod_subject(work_date: NaiveDate) -> String {
    format!(
        "Agency_EOD_Summary_{:02}.{:02}.{:04}",
        work_date.month(),
        work_date.day(),
        work_date.year()
    )
}

/// Build the email from local entries already limited to one associate and work day.
///
/// Entries waiting to be deleted are left out. Queued and Needs review rows stay in
/// the body. The notice is separate and is not part of the copied text.
pub fn render_eod(work_date: NaiveDate, entries: &[Entry]) -> EodDraft {
    let included: Vec<&Entry> = entries
        .iter()
        .filter(|entry| !entry.pending_delete)
        .collect();
    let queued = included
        .iter()
        .filter(|entry| entry.sync_status == SyncStatus::Queued)
        .count();
    let needs_review = included
        .iter()
        .filter(|entry| entry.sync_status == SyncStatus::NeedsReview)
        .count();
    let mut sections = Vec::new();
    for task_type in [TaskType::Qa, TaskType::Trafficking, TaskType::PreviewLinkQa] {
        let mut platforms = Vec::new();
        for entry in &included {
            if entry.task_type == task_type && !platforms.contains(&entry.platform) {
                platforms.push(entry.platform);
            }
        }
        for platform in platforms {
            let mut lines = vec![fixed_heading(task_type, platform)];
            for entry in &included {
                if entry.task_type == task_type && entry.platform == platform {
                    lines.push(fixed_bullet(entry));
                }
            }
            sections.push(lines.join("\n"));
        }
    }
    let additional: Vec<&Entry> = included
        .iter()
        .copied()
        .filter(|entry| !is_fixed(entry.task_type))
        .collect();
    if !additional.is_empty() {
        let mut lines = vec!["Additional Tasks:".to_string()];
        for entry in additional {
            lines.push(additional_bullet(entry));
        }
        sections.push(lines.join("\n"));
    }
    let body = if sections.is_empty() {
        INTRO.to_string()
    } else {
        format!("{INTRO}\n\n{}", sections.join("\n\n"))
    };
    EodDraft {
        subject: eod_subject(work_date),
        body,
        notice: unsynced_notice(queued, needs_review),
    }
}

fn is_fixed(task_type: TaskType) -> bool {
    matches!(
        task_type,
        TaskType::Qa | TaskType::Trafficking | TaskType::PreviewLinkQa
    )
}

fn fixed_heading(task_type: TaskType, platform: Platform) -> String {
    let platform = platform.as_str();
    match task_type {
        TaskType::Qa => format!("Performed QA for the below Campaigns on {platform}:"),
        TaskType::Trafficking => format!("Trafficked Below Campaigns on {platform}:"),
        TaskType::PreviewLinkQa => {
            format!("Performed Preview links QA for the below Campaigns on {platform}:")
        }
        _ => unreachable!("only QA, Trafficking, and Preview Link QA use a fixed heading"),
    }
}

fn fixed_bullet(entry: &Entry) -> String {
    with_notes(&format!("- {}", entry.subject_line), entry.notes.as_deref())
}

fn additional_bullet(entry: &Entry) -> String {
    with_notes(
        &format!("- {} ({})", entry.subject_line, entry.task_type.as_str()),
        entry.notes.as_deref(),
    )
}

fn with_notes(line: &str, notes: Option<&str>) -> String {
    match notes.map(str::trim).filter(|notes| !notes.is_empty()) {
        Some(notes) => format!("{line} - {notes}"),
        None => line.to_string(),
    }
}

fn unsynced_notice(queued: usize, needs_review: usize) -> Option<String> {
    let total = queued + needs_review;
    if total == 0 {
        return None;
    }
    let (verb, included) = if total == 1 {
        (
            "is",
            "It is included below from the local log and is not on the sheet yet.",
        )
    } else {
        (
            "are",
            "They are included below from the local log and are not on the sheet yet.",
        )
    };
    if queued > 0 && needs_review > 0 {
        return Some(format!(
            "{total} entries {verb} not synced ({queued} Queued, {needs_review} Needs review). {included}"
        ));
    }
    if queued > 0 {
        let noun = if queued == 1 { "entry" } else { "entries" };
        return Some(format!("{queued} {noun} {verb} still Queued. {included}"));
    }
    let noun = if needs_review == 1 {
        "entry needs review"
    } else {
        "entries need review"
    };
    Some(format!("{needs_review} {noun}. {included}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::{work_date_for, FixedClock};
    use crate::model::{Platform, TaskType, COMPLETED_STATUS};
    use crate::validation::TaskInput;
    use crate::Tracker;
    use chrono::{NaiveDate, NaiveTime, TimeZone, Utc};

    fn sample(entries: &[Entry]) -> EodDraft {
        render_eod(NaiveDate::from_ymd_opt(2026, 10, 19).unwrap(), entries)
    }

    fn row(
        order: i64,
        subject: &str,
        platform: Platform,
        task_type: TaskType,
        notes: Option<&str>,
        status: SyncStatus,
    ) -> Entry {
        Entry {
            entry_id: format!("id-{order}"),
            save_order: order,
            saved_at: Utc
                .with_ymd_and_hms(2026, 10, 19, 12, 0, order as u32)
                .unwrap(),
            work_date: NaiveDate::from_ymd_opt(2026, 10, 19).unwrap(),
            subject_line: subject.to_string(),
            status: COMPLETED_STATUS.to_string(),
            associate: "Sanket".to_string(),
            platform,
            minutes: 15,
            task_type,
            notes: notes.map(str::to_string),
            sheet_row_number: None,
            sync_status: status,
            next_retry_at: None,
            retry_count: 0,
            pre_edit: None,
            pending_delete: false,
        }
    }

    #[test]
    fn the_example_in_the_prd_matches_the_subject_and_body() {
        let entries = vec![
            row(
                1,
                "Campaign Alpha",
                Platform::Facebook,
                TaskType::Qa,
                None,
                SyncStatus::Synced,
            ),
            row(
                2,
                "Campaign Beta",
                Platform::Facebook,
                TaskType::Qa,
                Some("resized"),
                SyncStatus::Queued,
            ),
            row(
                3,
                "Campaign Gamma",
                Platform::Dv360,
                TaskType::Qa,
                None,
                SyncStatus::Synced,
            ),
            row(
                4,
                "Campaign Delta",
                Platform::Facebook,
                TaskType::Trafficking,
                None,
                SyncStatus::Synced,
            ),
            row(
                5,
                "Team meeting",
                Platform::None,
                TaskType::Operations,
                None,
                SyncStatus::Synced,
            ),
            row(
                6,
                "Weekly numbers",
                Platform::Excel,
                TaskType::Reporting,
                Some("final"),
                SyncStatus::Synced,
            ),
        ];
        let draft = sample(&entries);
        assert_eq!(draft.subject, "Agency_EOD_Summary_10.19.2026");
        assert_eq!(
            draft.body,
            "Hi Team,\n\nPlease find today\u{2019}s updates below:\n\nPerformed QA for the below Campaigns on Facebook:\n- Campaign Alpha\n- Campaign Beta - resized\n\nPerformed QA for the below Campaigns on DV360:\n- Campaign Gamma\n\nTrafficked Below Campaigns on Facebook:\n- Campaign Delta\n\nAdditional Tasks:\n- Team meeting (Operations)\n- Weekly numbers (Reporting) - final"
        );
        assert_eq!(
            draft.notice.as_deref(),
            Some("1 entry is still Queued. It is included below from the local log and is not on the sheet yet.")
        );
        assert!(!draft.body.contains("Queued"));
        assert!(!draft.body.contains("Synced"));
    }

    #[test]
    fn a_meta_note_does_not_change_a_facebook_heading() {
        let entries = vec![row(
            1,
            "Campaign Alpha",
            Platform::Facebook,
            TaskType::Qa,
            Some("Meta"),
            SyncStatus::Synced,
        )];
        let draft = sample(&entries);
        assert!(draft
            .body
            .contains("Performed QA for the below Campaigns on Facebook:"));
        assert!(draft.body.contains("- Campaign Alpha - Meta"));
        assert!(!draft.body.contains("on Meta"));
        assert!(draft.notice.is_none());
    }

    #[test]
    fn one_am_uses_the_previous_work_day_in_the_subject() {
        let work_date = work_date_for(
            NaiveDate::from_ymd_opt(2026, 11, 1).unwrap(),
            NaiveTime::from_hms_opt(1, 0, 0).unwrap(),
        );
        assert_eq!(eod_subject(work_date), "Agency_EOD_Summary_10.31.2026");
    }

    #[test]
    fn repeated_subjects_and_preview_link_qa_stay_in_save_order() {
        let entries = vec![
            row(
                1,
                "Same name",
                Platform::YouTube,
                TaskType::PreviewLinkQa,
                None,
                SyncStatus::Synced,
            ),
            row(
                2,
                "Same name",
                Platform::YouTube,
                TaskType::PreviewLinkQa,
                None,
                SyncStatus::NeedsReview,
            ),
            row(
                3,
                "Standup",
                Platform::None,
                TaskType::ClientCall,
                None,
                SyncStatus::NeedsReview,
            ),
        ];
        let draft = sample(&entries);
        assert_eq!(
            draft.body,
            "Hi Team,\n\nPlease find today\u{2019}s updates below:\n\nPerformed Preview links QA for the below Campaigns on YouTube:\n- Same name\n- Same name\n\nAdditional Tasks:\n- Standup (Client Call)"
        );
        assert_eq!(
            draft.notice.as_deref(),
            Some("2 entries need review. They are included below from the local log and are not on the sheet yet.")
        );
    }

    #[test]
    fn a_delete_waiting_on_the_sheet_is_left_out() {
        let mut dropping = row(
            1,
            "Gone",
            Platform::Facebook,
            TaskType::Qa,
            None,
            SyncStatus::Queued,
        );
        dropping.pending_delete = true;
        let draft = sample(&[dropping]);
        assert_eq!(draft.body, INTRO);
        assert!(draft.notice.is_none());
    }

    #[test]
    fn a_history_edit_is_what_the_email_uses() {
        let db = crate::Database::open_in_memory().unwrap();
        db.set_associate_name("Sanket").unwrap();
        let tracker = Tracker::new(
            db,
            FixedClock {
                now: Utc.with_ymd_and_hms(2026, 10, 19, 12, 0, 0).unwrap(),
                today: NaiveDate::from_ymd_opt(2026, 10, 19).unwrap(),
            },
        );
        let crate::SaveOutcome::Saved(entries) = tracker
            .save_tasks(
                &[TaskInput {
                    subject_line: "Old name".into(),
                    platform: "Facebook".into(),
                    minutes: "15".into(),
                    task_type: "QA".into(),
                    notes: String::new(),
                }],
                false,
            )
            .unwrap()
        else {
            panic!("saved");
        };
        assert!(matches!(
            tracker
                .edit_entry(
                    &entries[0].entry_id,
                    &crate::EditInput {
                        subject_line: "Campaign Alpha".into(),
                        platform: "Facebook".into(),
                        minutes: "15".into(),
                        task_type: "QA".into(),
                        notes: String::new(),
                        work_date: "10-19-2026".into(),
                    },
                    true,
                )
                .unwrap(),
            crate::EditOutcome::Saved(_)
        ));
        let draft = tracker.end_of_day().unwrap();
        assert!(draft.body.contains("- Campaign Alpha"));
        assert!(!draft.body.contains("Old name"));
    }
}
