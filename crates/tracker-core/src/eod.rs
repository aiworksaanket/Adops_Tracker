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
            if !is_campaign_task(entry) || entry.task_type != Some(task_type) {
                continue;
            }
            let Some(platform) = entry.platform else {
                continue;
            };
            if !platforms.contains(&platform) {
                platforms.push(platform);
            }
        }
        for platform in platforms {
            let mut lines = vec![fixed_heading(task_type, platform)];
            for entry in &included {
                if is_campaign_task(entry)
                    && entry.task_type == Some(task_type)
                    && entry.platform == Some(platform)
                {
                    lines.push(fixed_bullet(entry));
                }
            }
            sections.push(lines.join("\n"));
        }
    }
    let additional: Vec<&Entry> = included
        .iter()
        .copied()
        .filter(|entry| !(is_campaign_task(entry) && is_fixed(entry.task_type)))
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

/// A campaign row starts with "Multicultural" and names a real platform.
/// EOD-only summaries, Platform None, and a blank platform stay out.
fn is_campaign_task(entry: &Entry) -> bool {
    if entry.eod_only {
        return false;
    }
    let Some(platform) = entry.platform else {
        return false;
    };
    if platform == Platform::None {
        return false;
    }
    entry
        .subject_line
        .trim_start()
        .get(.."Multicultural".len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("Multicultural"))
}

fn is_fixed(task_type: Option<TaskType>) -> bool {
    matches!(
        task_type,
        Some(TaskType::Qa | TaskType::Trafficking | TaskType::PreviewLinkQa)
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
    let line = match entry.task_type {
        Some(task_type) => format!("- {} ({})", entry.subject_line, task_type.as_str()),
        None => format!("- {}", entry.subject_line),
    };
    with_notes(&line, entry.notes.as_deref())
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
            platform: Some(platform),
            minutes: 15,
            task_type: Some(task_type),
            notes: notes.map(str::to_string),
            sheet_row_number: None,
            sync_status: status,
            next_retry_at: None,
            retry_count: 0,
            pre_edit: None,
            pending_delete: false,
            eod_only: false,
        }
    }

    #[test]
    fn the_example_in_the_prd_matches_the_subject_and_body() {
        let entries = vec![
            row(
                1,
                "Multicultural Campaign Alpha",
                Platform::Facebook,
                TaskType::Qa,
                None,
                SyncStatus::Synced,
            ),
            row(
                2,
                "Multicultural Campaign Beta",
                Platform::Facebook,
                TaskType::Qa,
                Some("resized"),
                SyncStatus::Queued,
            ),
            row(
                3,
                "Multicultural Campaign Gamma",
                Platform::Dv360,
                TaskType::Qa,
                None,
                SyncStatus::Synced,
            ),
            row(
                4,
                "Multicultural Campaign Delta",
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
            "Hi Team,\n\nPlease find today\u{2019}s updates below:\n\nPerformed QA for the below Campaigns on Facebook:\n- Multicultural Campaign Alpha\n- Multicultural Campaign Beta - resized\n\nPerformed QA for the below Campaigns on DV360:\n- Multicultural Campaign Gamma\n\nTrafficked Below Campaigns on Facebook:\n- Multicultural Campaign Delta\n\nAdditional Tasks:\n- Team meeting (Operations)\n- Weekly numbers (Reporting) - final"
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
            "Multicultural Campaign Alpha",
            Platform::Facebook,
            TaskType::Qa,
            Some("Meta"),
            SyncStatus::Synced,
        )];
        let draft = sample(&entries);
        assert!(draft
            .body
            .contains("Performed QA for the below Campaigns on Facebook:"));
        assert!(draft.body.contains("- Multicultural Campaign Alpha - Meta"));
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
                "Multicultural Same name",
                Platform::YouTube,
                TaskType::PreviewLinkQa,
                None,
                SyncStatus::Synced,
            ),
            row(
                2,
                "Multicultural Same name",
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
            "Hi Team,\n\nPlease find today\u{2019}s updates below:\n\nPerformed Preview links QA for the below Campaigns on YouTube:\n- Multicultural Same name\n- Multicultural Same name\n\nAdditional Tasks:\n- Standup (Client Call)"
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
                    eod_only: false,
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
                        eod_only: false,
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

    #[test]
    fn multicultural_qa_on_dv360_uses_the_qa_heading() {
        let draft = sample(&[row(
            1,
            "Multicultural Spring Flight",
            Platform::Dv360,
            TaskType::Qa,
            None,
            SyncStatus::Synced,
        )]);
        assert!(draft
            .body
            .contains("Performed QA for the below Campaigns on DV360:\n- Multicultural Spring Flight"));
        assert!(!draft.body.contains("Additional Tasks:"));
    }

    #[test]
    fn multicultural_trafficking_uses_the_trafficking_heading() {
        let draft = sample(&[row(
            1,
            "Multicultural Launch",
            Platform::Facebook,
            TaskType::Trafficking,
            None,
            SyncStatus::Synced,
        )]);
        assert!(draft
            .body
            .contains("Trafficked Below Campaigns on Facebook:\n- Multicultural Launch"));
        assert!(!draft.body.contains("Additional Tasks:"));
    }

    #[test]
    fn multicultural_preview_link_qa_uses_that_heading() {
        let draft = sample(&[row(
            1,
            "Multicultural Preview Set",
            Platform::YouTube,
            TaskType::PreviewLinkQa,
            None,
            SyncStatus::Synced,
        )]);
        assert!(draft.body.contains(
            "Performed Preview links QA for the below Campaigns on YouTube:\n- Multicultural Preview Set"
        ));
        assert!(!draft.body.contains("Additional Tasks:"));
    }

    #[test]
    fn an_ordinary_qa_task_on_none_stays_under_additional_tasks() {
        let draft = sample(&[row(
            1,
            "Checked Pacing Doc - Tier 2",
            Platform::None,
            TaskType::Qa,
            None,
            SyncStatus::Synced,
        )]);
        assert_eq!(
            draft.body,
            "Hi Team,\n\nPlease find today\u{2019}s updates below:\n\nAdditional Tasks:\n- Checked Pacing Doc - Tier 2 (QA)"
        );
        assert!(!draft.body.contains("on None"));
    }

    #[test]
    fn a_non_multicultural_trafficking_task_stays_under_additional_tasks() {
        let draft = sample(&[row(
            1,
            "Built the placement list",
            Platform::Dv360,
            TaskType::Trafficking,
            None,
            SyncStatus::Synced,
        )]);
        assert!(draft
            .body
            .contains("Additional Tasks:\n- Built the placement list (Trafficking)"));
        assert!(!draft.body.contains("Trafficked Below Campaigns"));
    }

    #[test]
    fn multicultural_with_platform_none_stays_under_additional_tasks() {
        let draft = sample(&[row(
            1,
            "Multicultural Office Hours",
            Platform::None,
            TaskType::Qa,
            None,
            SyncStatus::Synced,
        )]);
        assert!(draft
            .body
            .contains("Additional Tasks:\n- Multicultural Office Hours (QA)"));
        assert!(!draft.body.contains("Performed QA"));
        assert!(!draft.body.contains("on None"));
    }

    #[test]
    fn lowercase_or_indented_multicultural_is_still_a_campaign() {
        let draft = sample(&[
            row(
                1,
                "  multicultural Evening Flight",
                Platform::Dv360,
                TaskType::Qa,
                None,
                SyncStatus::Synced,
            ),
            row(
                2,
                "MULTICULTURAL Morning Flight",
                Platform::Facebook,
                TaskType::Qa,
                None,
                SyncStatus::Synced,
            ),
        ]);
        assert!(draft
            .body
            .contains("Performed QA for the below Campaigns on DV360:\n-   multicultural Evening Flight"));
        assert!(draft.body.contains(
            "Performed QA for the below Campaigns on Facebook:\n- MULTICULTURAL Morning Flight"
        ));
        assert!(!draft.body.contains("Additional Tasks:"));
    }

    #[test]
    fn an_eod_only_task_is_listed_once_under_additional_tasks() {
        let mut summary = row(
            1,
            "Multicultural Wrap Up",
            Platform::Dv360,
            TaskType::Qa,
            None,
            SyncStatus::Synced,
        );
        summary.eod_only = true;
        let draft = sample(&[summary]);
        assert!(draft
            .body
            .contains("Additional Tasks:\n- Multicultural Wrap Up (QA)"));
        assert!(!draft.body.contains("Performed QA"));
        assert_eq!(draft.body.matches("Multicultural Wrap Up").count(), 1);
    }

    #[test]
    fn campaign_headings_never_say_on_none() {
        let mut eod_only = row(
            4,
            "Multicultural Local Recap",
            Platform::Dv360,
            TaskType::Qa,
            Some("sent"),
            SyncStatus::Synced,
        );
        eod_only.eod_only = true;
        let mut blank_platform = row(
            5,
            "Multicultural Missing Platform",
            Platform::Dv360,
            TaskType::Trafficking,
            None,
            SyncStatus::Synced,
        );
        blank_platform.platform = None;
        let draft = sample(&[
            row(
                1,
                "Multicultural Spring Flight",
                Platform::Dv360,
                TaskType::Qa,
                None,
                SyncStatus::Synced,
            ),
            row(
                2,
                "Multicultural Launch",
                Platform::Facebook,
                TaskType::Trafficking,
                None,
                SyncStatus::Synced,
            ),
            row(
                3,
                "Multicultural Preview Set",
                Platform::YouTube,
                TaskType::PreviewLinkQa,
                None,
                SyncStatus::Synced,
            ),
            eod_only,
            blank_platform,
            row(
                6,
                "Checked Pacing Doc - Tier 2",
                Platform::None,
                TaskType::Qa,
                None,
                SyncStatus::Synced,
            ),
            row(
                7,
                "Built the placement list",
                Platform::Dv360,
                TaskType::Trafficking,
                None,
                SyncStatus::Synced,
            ),
            row(
                8,
                "  multicultural Evening Flight",
                Platform::Cm360,
                TaskType::Qa,
                None,
                SyncStatus::Synced,
            ),
            row(
                9,
                "Multicultural Office Hours",
                Platform::None,
                TaskType::Qa,
                None,
                SyncStatus::Synced,
            ),
        ]);
        assert!(!draft.body.contains("on None"));
        assert_eq!(draft.body.matches("Multicultural Local Recap").count(), 1);
        assert_eq!(
            draft.body,
            "Hi Team,\n\nPlease find today\u{2019}s updates below:\n\nPerformed QA for the below Campaigns on DV360:\n- Multicultural Spring Flight\n\nPerformed QA for the below Campaigns on CM360:\n-   multicultural Evening Flight\n\nTrafficked Below Campaigns on Facebook:\n- Multicultural Launch\n\nPerformed Preview links QA for the below Campaigns on YouTube:\n- Multicultural Preview Set\n\nAdditional Tasks:\n- Multicultural Local Recap (QA) - sent\n- Multicultural Missing Platform (Trafficking)\n- Checked Pacing Doc - Tier 2 (QA)\n- Built the placement list (Trafficking)\n- Multicultural Office Hours (QA)"
        );
    }
}
