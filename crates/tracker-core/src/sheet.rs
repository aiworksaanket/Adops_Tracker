use chrono::{Datelike, NaiveDate};

use crate::error::Error;

/// Hidden helper column. Column L is the first column after Notes.
pub const ENTRY_ID_COLUMN: &str = "L";
pub const ENTRY_ID_HEADER: &str = "Entry ID";

/// Column H. Each task's time is stored here. Total Min and Total Hr are footer labels, not columns.
pub const MINS_COLUMN_INDEX: usize = 7;
pub const MINS_HEADER: &str = "Mins";

/// One cell written to the sheet. `number` is set for real dates and for Mins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SheetCell {
    pub display: String,
    pub number: Option<i64>,
}

impl SheetCell {
    pub fn text(value: impl Into<String>) -> Self {
        Self {
            display: value.into(),
            number: None,
        }
    }

    pub fn number(value: i64, display: impl Into<String>) -> Self {
        Self {
            display: display.into(),
            number: Some(value),
        }
    }

    pub fn blank() -> Self {
        Self {
            display: String::new(),
            number: None,
        }
    }
}

/// Dropdown lists and date storage from the hand-entered template row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowTemplate {
    pub dates_are_serials: bool,
    pub status_options: Vec<String>,
    pub associate_options: Vec<String>,
    pub platform_options: Vec<String>,
    pub task_type_options: Vec<String>,
}

/// The sheet's own spelling, including trailing spaces. Case and surrounding
/// spaces on the typed value are ignored.
pub fn match_dropdown_option<'a>(typed: &str, options: &'a [String]) -> Option<&'a str> {
    let folded = typed.trim();
    if folded.is_empty() {
        return None;
    }
    options
        .iter()
        .find(|option| option.trim().eq_ignore_ascii_case(folded))
        .map(String::as_str)
}

/// Google Sheets date serial for a real date. The epoch matches a hand-entered
/// `mm-dd-yyyy` cell: 2026-10-01 is 46296.
pub fn sheets_date_serial(date: NaiveDate) -> i64 {
    let epoch = NaiveDate::from_ymd_opt(1899, 12, 30).expect("epoch");
    (date - epoch).num_days()
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// The only spreadsheet the app may write until told to switch.
pub const TEST_SPREADSHEET_ID: &str = "1aMmpasd-bkrd7Clrtd5hHcbTkIqnOcDj1QY_N0p5PTI";

/// Worksheet title for the work day's month, such as `Oct 2026`. The app never creates this tab.
pub fn month_tab_name(work_date: NaiveDate) -> String {
    format!(
        "{} {}",
        MONTHS[work_date.month() as usize - 1],
        work_date.year()
    )
}

/// True only for an exact `Mon YYYY` title. `Tier - 1 (Oct 2026)` is not a month tab.
pub fn is_exact_month_tab(title: &str) -> bool {
    let title = title.trim();
    let mut parts = title.split(' ');
    let Some(month) = parts.next() else {
        return false;
    };
    let Some(year) = parts.next() else {
        return false;
    };
    if parts.next().is_some() {
        return false;
    }
    MONTHS.contains(&month)
        && year.len() == 4
        && year.chars().all(|character| character.is_ascii_digit())
}

/// Sheet spelling to store when `typed` matches existing associate values.
///
/// Prefers an exact trimmed spelling, then the most common spelling.
pub fn canonical_associate<'a>(typed: &str, existing: &'a [String]) -> Option<&'a str> {
    let trimmed = typed.trim();
    if trimmed.is_empty() {
        return None;
    }
    let folded = trimmed.to_lowercase();
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for name in existing {
        let name = name.trim();
        if name.is_empty() || name.eq_ignore_ascii_case("Associate") {
            continue;
        }
        if name.to_lowercase() != folded {
            continue;
        }
        if let Some(found) = counts.iter_mut().find(|(spelling, _)| *spelling == name) {
            found.1 += 1;
        } else {
            counts.push((name, 1));
        }
    }
    if let Some((exact, _)) = counts.iter().find(|(spelling, _)| *spelling == trimmed) {
        return Some(*exact);
    }
    counts
        .into_iter()
        .max_by_key(|(_, count)| *count)
        .map(|(spelling, _)| spelling)
}

/// Date and Completed Date, as written in the tracker.
pub fn format_sheet_date(work_date: NaiveDate) -> String {
    format!(
        "{:02}-{:02}-{:04}",
        work_date.month(),
        work_date.day(),
        work_date.year()
    )
}

/// Date columns for one tracker row. Completed Date is the same value as Date.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrackerDates {
    pub date: NaiveDate,
    pub completed_date: NaiveDate,
}

pub fn tracker_dates(work_date: NaiveDate) -> TrackerDates {
    TrackerDates {
        date: work_date,
        completed_date: work_date,
    }
}

/// The totals footer is the row that contains `Total Min =`.
pub fn find_footer_row(rows: &[Vec<String>]) -> Option<i64> {
    rows.iter()
        .position(|row| row.iter().any(|cell| cell.trim().contains("Total Min =")))
        .and_then(|index| i64::try_from(index).ok().map(|index| index + 1))
}

/// Where a new data row is inserted, as a 0-based index.
///
/// With a footer, the row goes after the last non-empty row above that footer,
/// so blank padding stays between the data and `Total Min =`. Without a
/// footer, it goes after the last non-empty row.
pub fn insert_index(rows: &[Vec<String>]) -> usize {
    if let Some(footer) = find_footer_row(rows) {
        let footer_index = usize::try_from(footer - 1).unwrap_or(0);
        let above = &rows[..footer_index.min(rows.len())];
        return above
            .iter()
            .rposition(|row| !row_is_blank(row))
            .map(|index| index + 1)
            .unwrap_or(0)
            .min(footer_index);
    }
    rows.iter()
        .rposition(|row| !row_is_blank(row))
        .map(|index| index + 1)
        .unwrap_or(0)
}

fn row_is_blank(row: &[String]) -> bool {
    row.iter().all(|cell| cell.trim().is_empty())
}

/// Inserting on the footer's current row shifts that footer down by one.
pub fn data_row_above_footer(footer_row: i64) -> Result<i64, Error> {
    if footer_row <= 1 {
        Err(Error::InvalidSheetRow)
    } else {
        Ok(footer_row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dropdown_match_keeps_the_sheet_spelling_including_a_trailing_space() {
        let options = vec!["Sanket ".to_string(), "Abhijit ".to_string()];
        assert_eq!(match_dropdown_option("sanket", &options), Some("Sanket "));
        assert_eq!(
            match_dropdown_option("  Sanket  ", &options),
            Some("Sanket ")
        );
        assert_eq!(match_dropdown_option("Nope", &options), None);
    }

    #[test]
    fn october_first_2026_is_the_hand_entered_date_serial() {
        let date = NaiveDate::from_ymd_opt(2026, 10, 1).unwrap();
        assert_eq!(sheets_date_serial(date), 46296);
    }

    #[test]
    fn completed_date_matches_the_work_date() {
        let work_date = NaiveDate::from_ymd_opt(2026, 10, 19).unwrap();
        let dates = tracker_dates(work_date);
        assert_eq!(dates.date, work_date);
        assert_eq!(dates.completed_date, work_date);
    }

    #[test]
    fn a_new_row_goes_after_the_last_data_row_and_above_blank_padding() {
        let mut footer = vec![String::new(); 8];
        footer[5] = "Total Min =".to_string();
        let rows = vec![
            vec!["Date".to_string(), "Subject Line".to_string()],
            vec!["10-19-2026".to_string(), "Campaign_A".to_string()],
            vec![String::new(), String::new()],
            vec![String::new(), String::new()],
            footer,
        ];
        assert_eq!(find_footer_row(&rows), Some(5));
        assert_eq!(insert_index(&rows), 2);
    }

    #[test]
    fn a_sheet_without_total_min_appends_after_the_last_data_row() {
        let rows = vec![
            vec!["Date".to_string()],
            vec!["10-01-2026".to_string(), "Existing".to_string()],
            vec![String::new()],
        ];
        assert!(find_footer_row(&rows).is_none());
        assert_eq!(insert_index(&rows), 2);
        assert_eq!(insert_index(&[]), 0);
    }

    #[test]
    fn a_one_am_shift_keeps_the_previous_months_tab_and_date() {
        use crate::clock::work_date_for;
        use chrono::NaiveTime;
        let local_date = NaiveDate::from_ymd_opt(2026, 11, 1).unwrap();
        let work_date = work_date_for(local_date, NaiveTime::from_hms_opt(1, 0, 0).unwrap());
        assert_eq!(work_date, NaiveDate::from_ymd_opt(2026, 10, 31).unwrap());
        assert_eq!(month_tab_name(work_date), "Oct 2026");
        assert!(is_exact_month_tab("Oct 2026"));
        assert!(is_exact_month_tab(" Oct 2026 "));
        assert!(!is_exact_month_tab("October"));
        assert!(!is_exact_month_tab("Sept 2026"));
        assert!(!is_exact_month_tab("Tier - 1 (Oct 2026)"));
        assert_eq!(format_sheet_date(work_date), "10-31-2026");
        let dates = tracker_dates(work_date);
        assert_eq!(format_sheet_date(dates.completed_date), "10-31-2026");
        assert_eq!(ENTRY_ID_COLUMN, "L");
    }

    #[test]
    fn a_match_uses_the_sheet_spelling() {
        let existing = vec![
            "Associate".to_string(),
            "sanket".to_string(),
            "Sanket".to_string(),
            "Sanket".to_string(),
        ];
        assert_eq!(canonical_associate("  Sanket ", &existing), Some("Sanket"));
        assert_eq!(canonical_associate("SANKET", &existing), Some("Sanket"));
        assert_eq!(canonical_associate("New Person", &existing), None);
    }

    #[test]
    fn total_min_without_the_equals_sign_is_not_a_footer() {
        let rows = vec![vec!["Total Min".to_string(), "Total Hr".to_string()]];
        assert!(find_footer_row(&rows).is_none());
        assert_eq!(insert_index(&rows), 1);
    }
}
