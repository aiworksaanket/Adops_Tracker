use chrono::{DateTime, NaiveDate, Utc};

/// Sheet and local status for a logged task. Always `Completed`.
pub const COMPLETED_STATUS: &str = "Completed";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Facebook,
    Cm360,
    Dv360,
    GoogleAds,
    Multiplatform,
    None,
    Spreadsheet,
    Excel,
    YouTube,
    Website,
}

impl Platform {
    pub fn as_str(self) -> &'static str {
        match self {
            Platform::Facebook => "Facebook",
            Platform::Cm360 => "CM360",
            Platform::Dv360 => "DV360",
            Platform::GoogleAds => "GoogleAds",
            Platform::Multiplatform => "Multiplatform",
            Platform::None => "None",
            Platform::Spreadsheet => "Spreadsheet",
            Platform::Excel => "Excel",
            Platform::YouTube => "YouTube",
            Platform::Website => "Website",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::all().into_iter().find(|item| item.as_str() == value)
    }

    pub fn all() -> [Self; 10] {
        [
            Platform::Facebook,
            Platform::Cm360,
            Platform::Dv360,
            Platform::GoogleAds,
            Platform::Multiplatform,
            Platform::None,
            Platform::Spreadsheet,
            Platform::Excel,
            Platform::YouTube,
            Platform::Website,
        ]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskType {
    ClientCall,
    Trafficking,
    Qa,
    PulledPreviewLinks,
    PreviewLinkQa,
    Floodlight,
    Training,
    Reporting,
    Operations,
    Optimization,
    CampaignTrafficking,
    CampaignQa,
}

impl TaskType {
    pub fn as_str(self) -> &'static str {
        match self {
            TaskType::ClientCall => "Client Call",
            TaskType::Trafficking => "Trafficking",
            TaskType::Qa => "QA",
            TaskType::PulledPreviewLinks => "Pulled Preview Links",
            TaskType::PreviewLinkQa => "Preview Link QA",
            TaskType::Floodlight => "Floodlight",
            TaskType::Training => "Training",
            TaskType::Reporting => "Reporting",
            TaskType::Operations => "Operations",
            TaskType::Optimization => "Optimization",
            TaskType::CampaignTrafficking => "Campaign Trafficking",
            TaskType::CampaignQa => "Campaign QA",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::all().into_iter().find(|item| item.as_str() == value)
    }

    pub fn all() -> [Self; 12] {
        [
            TaskType::ClientCall,
            TaskType::Trafficking,
            TaskType::Qa,
            TaskType::PulledPreviewLinks,
            TaskType::PreviewLinkQa,
            TaskType::Floodlight,
            TaskType::Training,
            TaskType::Reporting,
            TaskType::Operations,
            TaskType::Optimization,
            TaskType::CampaignTrafficking,
            TaskType::CampaignQa,
        ]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncStatus {
    Queued,
    Synced,
    NeedsReview,
}

impl SyncStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            SyncStatus::Queued => "queued",
            SyncStatus::Synced => "synced",
            SyncStatus::NeedsReview => "needs_review",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "queued" => Some(SyncStatus::Queued),
            "synced" => Some(SyncStatus::Synced),
            "needs_review" => Some(SyncStatus::NeedsReview),
            _ => None,
        }
    }
}

/// Values believed to be on the sheet before a queued edit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreEdit {
    pub subject_line: String,
    pub platform: Platform,
    pub task_type: TaskType,
    pub minutes: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub entry_id: String,
    pub save_order: i64,
    pub saved_at: DateTime<Utc>,
    pub work_date: NaiveDate,
    pub subject_line: String,
    pub status: String,
    pub associate: String,
    pub platform: Option<Platform>,
    pub minutes: u32,
    pub task_type: Option<TaskType>,
    pub notes: Option<String>,
    pub sheet_row_number: Option<i64>,
    pub sync_status: SyncStatus,
    pub next_retry_at: Option<DateTime<Utc>>,
    pub retry_count: u32,
    pub pre_edit: Option<PreEdit>,
    pub pending_delete: bool,
    /// Kept for the end-of-day email. It is not a Google Sheet row.
    pub eod_only: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropdown_spellings_match_the_prd() {
        let platforms: Vec<_> = Platform::all().iter().map(|item| item.as_str()).collect();
        assert_eq!(
            platforms,
            vec![
                "Facebook",
                "CM360",
                "DV360",
                "GoogleAds",
                "Multiplatform",
                "None",
                "Spreadsheet",
                "Excel",
                "YouTube",
                "Website",
            ]
        );
        let task_types: Vec<_> = TaskType::all().iter().map(|item| item.as_str()).collect();
        assert_eq!(
            task_types,
            vec![
                "Client Call",
                "Trafficking",
                "QA",
                "Pulled Preview Links",
                "Preview Link QA",
                "Floodlight",
                "Training",
                "Reporting",
                "Operations",
                "Optimization",
                "Campaign Trafficking",
                "Campaign QA",
            ]
        );
    }
}
