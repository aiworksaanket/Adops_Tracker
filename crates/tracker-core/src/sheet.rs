use chrono::{Datelike, NaiveDate};

use crate::error::Error;

/// Hidden helper column. Column L is the first column after Notes.
pub const ENTRY_ID_COLUMN: &str = "L";
pub const ENTRY_ID_HEADER: &str = "Entry ID";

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

/// The totals footer is the row that contains both labels, in one cell or across cells.
pub fn find_footer_row(rows: &[Vec<String>]) -> Option<i64> {
    rows.iter()
        .position(|row| is_totals_footer(row))
        .and_then(|index| i64::try_from(index).ok().map(|index| index + 1))
}

/// Inserting on the footer's current row shifts that footer down by one.
pub fn data_row_above_footer(footer_row: i64) -> Result<i64, Error> {
    if footer_row <= 1 {
        Err(Error::InvalidSheetRow)
    } else {
        Ok(footer_row)
    }
}

fn is_totals_footer(row: &[String]) -> bool {
    let text = row
        .iter()
        .map(|cell| cell.trim())
        .filter(|cell| !cell.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    text.contains("Total Min") && text.contains("Total Hr")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completed_date_matches_the_work_date() {
        let work_date = NaiveDate::from_ymd_opt(2026, 10, 19).unwrap();
        let dates = tracker_dates(work_date);
        assert_eq!(dates.date, work_date);
        assert_eq!(dates.completed_date, work_date);
    }

    #[test]
    fn new_rows_are_inserted_on_the_footer_row() {
        let rows = vec![
            vec!["Date".to_string(), "Subject Line".to_string()],
            vec!["10-19-2026".to_string(), "Campaign_A".to_string()],
            vec![String::new(), String::new()],
            vec!["Total Min".to_string(), "Total Hr".to_string()],
        ];
        assert_eq!(find_footer_row(&rows), Some(4));
        assert_eq!(data_row_above_footer(4).unwrap(), 4);
        assert!(data_row_above_footer(1).is_err());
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
    fn a_single_footer_label_still_counts() {
        let rows = vec![vec!["Total Min / Total Hr".to_string()]];
        assert_eq!(find_footer_row(&rows), Some(1));
    }
}
