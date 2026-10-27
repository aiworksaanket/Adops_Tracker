use std::collections::HashMap;

use chrono::{Datelike, NaiveDate};

use crate::model::{Entry, Platform, SyncStatus, TaskType};

/// Extra names that should display as one canonical platform. Add a row to extend this.
const PLATFORM_ALIASES: &[(&str, &str)] = &[
    ("dv360", "DV360"),
    ("display & video 360", "DV360"),
    ("cm360", "CM360"),
    ("campaign manager 360", "CM360"),
    ("meta", "Facebook"),
    ("fb", "Facebook"),
    ("facebook", "Facebook"),
    ("google ads", "GoogleAds"),
    ("googleads", "GoogleAds"),
    ("youtube", "YouTube"),
    ("you tube", "YouTube"),
];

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

/// One saved task as the email may read it. Strings stay raw until normalize.
#[derive(Debug, Clone)]
struct EodSource {
    entry_id: String,
    subject_line: String,
    platform: String,
    task_type: String,
    minutes: String,
    notes: Option<String>,
    eod_only: bool,
    pending_delete: bool,
    sync_status: SyncStatus,
}

/// Display copy used for grouping. Saved rows are not changed.
#[derive(Debug, Clone)]
struct DisplayTask {
    entry_id: String,
    subject: String,
    platform: Option<Platform>,
    task_type: Option<TaskType>,
    /// Positive whole minutes. Blank, zero, and bad values stay unset and are not printed.
    #[allow(dead_code)]
    minutes: Option<u32>,
    notes: Option<String>,
    eod_only: bool,
    sync_status: SyncStatus,
}

/// Build the email from local entries already limited to one associate and work day.
///
/// Entries waiting to be deleted are left out. Queued and Needs review rows stay in
/// the body. The notice is separate and is not part of the copied text.
pub fn render_eod(work_date: NaiveDate, entries: &[Entry]) -> EodDraft {
    let sources: Vec<EodSource> = entries.iter().map(EodSource::from_entry).collect();
    render_sources(work_date, &sources)
}

fn render_sources(work_date: NaiveDate, sources: &[EodSource]) -> EodDraft {
    let tasks = normalize_for_eod(sources);
    let queued = tasks
        .iter()
        .filter(|task| task.sync_status == SyncStatus::Queued)
        .count();
    let needs_review = tasks
        .iter()
        .filter(|task| task.sync_status == SyncStatus::NeedsReview)
        .count();
    let mut sections = Vec::new();
    for task_type in [TaskType::Qa, TaskType::Trafficking, TaskType::PreviewLinkQa] {
        let mut platforms = Vec::new();
        for task in &tasks {
            if !is_campaign_task(task) || task.task_type != Some(task_type) {
                continue;
            }
            let Some(platform) = task.platform else {
                continue;
            };
            if !platforms.contains(&platform) {
                platforms.push(platform);
            }
        }
        for platform in platforms {
            let mut lines = vec![fixed_heading(task_type, platform)];
            for task in &tasks {
                if is_campaign_task(task)
                    && task.task_type == Some(task_type)
                    && task.platform == Some(platform)
                {
                    lines.push(fixed_bullet(task));
                }
            }
            sections.push(lines.join("\n"));
        }
    }
    let additional: Vec<&DisplayTask> = tasks
        .iter()
        .filter(|task| !(is_campaign_task(task) && is_fixed(task.task_type)))
        .collect();
    if !additional.is_empty() {
        let mut lines = vec!["Additional Tasks:".to_string()];
        for task in additional {
            lines.push(additional_bullet(task));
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
        body: windows_newlines(&body),
        notice: unsynced_notice(queued, needs_review),
    }
}

fn normalize_for_eod(sources: &[EodSource]) -> Vec<DisplayTask> {
    let mut tasks = Vec::new();
    let mut index_of = HashMap::<String, usize>::new();
    for source in sources {
        if source.pending_delete || source.entry_id.trim().is_empty() {
            continue;
        }
        let task = DisplayTask::from_source(source);
        if let Some(&index) = index_of.get(&task.entry_id) {
            if pending_or_failed(&task) && !pending_or_failed(&tasks[index]) {
                tasks[index] = task;
            }
            continue;
        }
        index_of.insert(task.entry_id.clone(), tasks.len());
        tasks.push(task);
    }
    tasks
}

fn pending_or_failed(task: &DisplayTask) -> bool {
    matches!(
        task.sync_status,
        SyncStatus::Queued | SyncStatus::NeedsReview
    )
}

fn windows_newlines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', "\r\n")
}

/// A campaign row starts with Multicultural and names a real platform.
/// EOD-only summaries, Platform None, and a blank platform stay out.
fn is_campaign_task(task: &DisplayTask) -> bool {
    if task.eod_only {
        return false;
    }
    let Some(platform) = task.platform else {
        return false;
    };
    if platform == Platform::None {
        return false;
    }
    multicultural_subject(&task.subject)
}

fn multicultural_subject(subject: &str) -> bool {
    let folded = subject.trim_start().to_ascii_lowercase();
    folded.starts_with("multicultural")
        || folded.starts_with("multi-cultural")
        || folded.starts_with("multi cultural")
}

fn normalize_subject(raw: &str) -> String {
    let spaced = raw.replace('\u{00a0}', " ").replace('\t', " ");
    let mut collapsed = String::new();
    let mut previous_space = false;
    for character in spaced.chars() {
        if character == ' ' {
            if !previous_space {
                collapsed.push(' ');
            }
            previous_space = true;
        } else {
            collapsed.push(character);
            previous_space = false;
        }
    }
    let mut rest = collapsed.trim();
    loop {
        let Some(first) = rest.chars().next() else {
            break;
        };
        if matches!(first, '•' | '-' | '*' | '"' | '\'') {
            rest = rest[first.len_utf8()..].trim_start();
            continue;
        }
        break;
    }
    rest.to_string()
}

fn normalize_platform(raw: &str) -> Option<Platform> {
    let folded = raw
        .trim()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    if folded.is_empty() || folded == "none" || folded == "n/a" {
        return None;
    }
    if let Some((_, canonical)) = PLATFORM_ALIASES.iter().find(|(alias, _)| *alias == folded) {
        return Platform::parse(canonical);
    }
    Platform::all()
        .into_iter()
        .find(|item| item.as_str().eq_ignore_ascii_case(raw.trim()))
}

fn normalize_task_type(raw: &str) -> Option<TaskType> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    TaskType::all()
        .into_iter()
        .find(|item| item.as_str().eq_ignore_ascii_case(trimmed))
}

fn normalize_minutes(raw: &str) -> Option<u32> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    match trimmed.parse::<u32>() {
        Ok(value) if value > 0 => Some(value),
        _ => None,
    }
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

fn fixed_bullet(task: &DisplayTask) -> String {
    with_notes(&format!("- {}", task.subject), task.notes.as_deref())
}

fn additional_bullet(task: &DisplayTask) -> String {
    let line = match task.task_type {
        Some(task_type) => format!("- {} ({})", task.subject, task_type.as_str()),
        None => format!("- {}", task.subject),
    };
    with_notes(&line, task.notes.as_deref())
}

impl EodSource {
    fn from_entry(entry: &Entry) -> Self {
        Self {
            entry_id: entry.entry_id.clone(),
            subject_line: entry.subject_line.clone(),
            platform: entry
                .platform
                .map(|value| value.as_str().to_string())
                .unwrap_or_default(),
            task_type: entry
                .task_type
                .map(|value| value.as_str().to_string())
                .unwrap_or_default(),
            minutes: if entry.minutes == 0 {
                String::new()
            } else {
                entry.minutes.to_string()
            },
            notes: entry.notes.clone(),
            eod_only: entry.eod_only,
            pending_delete: entry.pending_delete,
            sync_status: entry.sync_status,
        }
    }
}

impl DisplayTask {
    fn from_source(source: &EodSource) -> Self {
        Self {
            entry_id: source.entry_id.clone(),
            subject: normalize_subject(&source.subject_line),
            platform: normalize_platform(&source.platform),
            task_type: normalize_task_type(&source.task_type),
            minutes: normalize_minutes(&source.minutes),
            notes: source.notes.clone(),
            eod_only: source.eod_only,
            sync_status: source.sync_status,
        }
    }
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
        let mut draft = render_eod(NaiveDate::from_ymd_opt(2026, 10, 19).unwrap(), entries);
        draft.body = draft.body.replace("\r\n", "\n");
        draft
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
            .contains("Performed QA for the below Campaigns on DV360:\n- multicultural Evening Flight"));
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
            "Hi Team,\n\nPlease find today\u{2019}s updates below:\n\nPerformed QA for the below Campaigns on DV360:\n- Multicultural Spring Flight\n\nPerformed QA for the below Campaigns on CM360:\n- multicultural Evening Flight\n\nTrafficked Below Campaigns on Facebook:\n- Multicultural Launch\n\nPerformed Preview links QA for the below Campaigns on YouTube:\n- Multicultural Preview Set\n\nAdditional Tasks:\n- Multicultural Local Recap (QA) - sent\n- Multicultural Missing Platform (Trafficking)\n- Checked Pacing Doc - Tier 2 (QA)\n- Built the placement list (Trafficking)\n- Multicultural Office Hours (QA)"
        );
    }

    fn source(
        id: &str,
        subject: &str,
        platform: &str,
        task_type: &str,
        minutes: &str,
        status: SyncStatus,
    ) -> EodSource {
        EodSource {
            entry_id: id.to_string(),
            subject_line: subject.to_string(),
            platform: platform.to_string(),
            task_type: task_type.to_string(),
            minutes: minutes.to_string(),
            notes: None,
            eod_only: false,
            pending_delete: false,
            sync_status: status,
        }
    }

    #[test]
    fn subjects_are_trimmed_for_display_and_saved_text_is_not_required_to_change() {
        assert_eq!(
            normalize_subject(" \u{00a0}•\t\"- * 'Multicultural  Launch  ' "),
            "Multicultural Launch '"
        );
        assert_eq!(normalize_subject("Checked  Pacing\tDoc"), "Checked Pacing Doc");
    }

    #[test]
    fn multi_cultural_spellings_are_campaigns_on_a_real_platform() {
        for subject in ["Multi-cultural Flight", "Multi cultural Flight", "MULTICULTURAL Flight"] {
            let draft = render_sources(
                NaiveDate::from_ymd_opt(2026, 10, 19).unwrap(),
                &[source("id-1", subject, "DV360", "QA", "10", SyncStatus::Synced)],
            );
            assert!(
                draft.body.replace("\r\n", "\n").contains(&format!(
                    "Performed QA for the below Campaigns on DV360:\n- {subject}"
                )),
                "{subject}"
            );
        }
    }

    #[test]
    fn platform_aliases_use_one_name_and_blank_values_are_not_a_platform() {
        assert_eq!(normalize_platform("dv360"), Some(Platform::Dv360));
        assert_eq!(normalize_platform("Display & Video 360"), Some(Platform::Dv360));
        assert_eq!(normalize_platform("cm360"), Some(Platform::Cm360));
        assert_eq!(normalize_platform("Campaign Manager 360"), Some(Platform::Cm360));
        assert_eq!(normalize_platform("Meta"), Some(Platform::Facebook));
        assert_eq!(normalize_platform("FB"), Some(Platform::Facebook));
        assert_eq!(normalize_platform("facebook"), Some(Platform::Facebook));
        assert_eq!(normalize_platform(""), None);
        assert_eq!(normalize_platform("None"), None);
        assert_eq!(normalize_platform("N/A"), None);
        let draft = render_sources(
            NaiveDate::from_ymd_opt(2026, 10, 19).unwrap(),
            &[source(
                "id-1",
                "Multicultural Flight",
                "Meta",
                "qa",
                "10",
                SyncStatus::Synced,
            )],
        );
        assert!(draft.body.contains("on Facebook:"));
        assert!(!draft.body.contains("on Meta"));
        assert!(!draft.body.contains("on None"));
    }

    #[test]
    fn unknown_or_blank_task_types_stay_under_additional_tasks() {
        assert_eq!(normalize_task_type("qa"), Some(TaskType::Qa));
        assert_eq!(normalize_task_type("preview link qa"), Some(TaskType::PreviewLinkQa));
        assert_eq!(normalize_task_type(""), None);
        assert_eq!(normalize_task_type("Not a type"), None);
        let draft = render_sources(
            NaiveDate::from_ymd_opt(2026, 10, 19).unwrap(),
            &[source(
                "id-1",
                "Multicultural Flight",
                "DV360",
                "mystery",
                "10",
                SyncStatus::Synced,
            )],
        );
        let body = draft.body.replace("\r\n", "\n");
        assert!(body.contains("Additional Tasks:\n- Multicultural Flight"));
        assert!(!body.contains("Performed QA"));
    }

    #[test]
    fn minutes_keep_whole_numbers_and_show_nothing_for_blank_zero_or_junk() {
        assert_eq!(normalize_minutes("10"), Some(10));
        assert_eq!(normalize_minutes(" 15 "), Some(15));
        assert_eq!(normalize_minutes(""), None);
        assert_eq!(normalize_minutes("0"), None);
        assert_eq!(normalize_minutes("10.5"), None);
        assert_eq!(normalize_minutes("soon"), None);
        let draft = render_sources(
            NaiveDate::from_ymd_opt(2026, 10, 19).unwrap(),
            &[
                source("id-1", "Checked Pacing Doc - Tier 2", "None", "QA", "0", SyncStatus::Synced),
                source("id-2", "Notes only", "None", "QA", "soon", SyncStatus::Synced),
            ],
        );
        assert!(!draft.body.contains("0 min"));
        assert!(!draft.body.contains("soon"));
        assert!(draft.body.contains("Checked Pacing Doc - Tier 2"));
        assert!(draft.body.contains("Notes only"));
    }

    #[test]
    fn identical_subjects_with_different_entry_ids_both_appear() {
        let draft = render_sources(
            NaiveDate::from_ymd_opt(2026, 10, 19).unwrap(),
            &[
                source("id-him", "Multicultural_Flight_DV360 - HIM", "DV360", "QA", "10", SyncStatus::Synced),
                source("id-pun", "Multicultural_Flight_DV360 - PUN", "DV360", "QA", "12", SyncStatus::Synced),
                source("id-a", "Same subject", "DV360", "QA", "10", SyncStatus::Synced),
                source("id-b", "Same subject", "DV360", "QA", "10", SyncStatus::Synced),
            ],
        );
        let body = draft.body.replace("\r\n", "\n");
        assert_eq!(body.matches("Multicultural_Flight_DV360 - HIM").count(), 1);
        assert_eq!(body.matches("Multicultural_Flight_DV360 - PUN").count(), 1);
        assert_eq!(body.matches("- Same subject").count(), 2);
    }

    #[test]
    fn the_same_entry_id_from_the_sheet_and_the_local_queue_appears_once() {
        let mut sheet = source(
            "same-id",
            "Multicultural Old",
            "DV360",
            "QA",
            "10",
            SyncStatus::Synced,
        );
        let mut local = source(
            "same-id",
            "Multicultural Current",
            "DV360",
            "QA",
            "10",
            SyncStatus::Queued,
        );
        sheet.notes = Some("sheet".into());
        local.notes = Some("local".into());
        let draft = render_sources(
            NaiveDate::from_ymd_opt(2026, 10, 19).unwrap(),
            &[sheet, local],
        );
        let body = draft.body.replace("\r\n", "\n");
        assert_eq!(body.matches("same-id").count(), 0);
        assert_eq!(body.matches("Multicultural Current").count(), 1);
        assert!(!body.contains("Multicultural Old"));
        assert!(body.contains("local"));
    }

    #[test]
    fn pending_and_failed_rows_stay_in_the_email() {
        let draft = sample(&[
            row(1, "Multicultural Flight", Platform::Dv360, TaskType::Qa, None, SyncStatus::Queued),
            row(2, "Needs a look", Platform::None, TaskType::Qa, None, SyncStatus::NeedsReview),
        ]);
        assert!(draft.body.contains("Multicultural Flight"));
        assert!(draft.body.contains("Needs a look"));
        assert!(draft.notice.is_some());
    }

    #[test]
    fn the_copied_body_uses_windows_line_endings() {
        let draft = render_eod(
            NaiveDate::from_ymd_opt(2026, 10, 19).unwrap(),
            &[row(1, "Checked Pacing Doc - Tier 2", Platform::None, TaskType::Qa, None, SyncStatus::Synced)],
        );
        assert!(draft.body.contains("\r\n"));
        assert!(!draft.body.replace("\r\n", "").contains('\n'));
    }
}
