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

/// Month and year label, such as `Oct 2026`. Associate tabs use this after the name.
pub fn month_tab_name(work_date: NaiveDate) -> String {
    format!("{} {}", month_abbrev(work_date), work_date.year())
}

pub fn month_abbrev(work_date: NaiveDate) -> &'static str {
    MONTHS[work_date.month() as usize - 1]
}

/// The calendar month before `work_date`.
pub fn previous_month(work_date: NaiveDate) -> NaiveDate {
    let first = NaiveDate::from_ymd_opt(work_date.year(), work_date.month(), 1)
        .expect("the first day of a month");
    first
        .pred_opt()
        .expect("the day before the first of the month")
}

/// A year-less tab such as `Sanket - Oct` is the 2026 tab. Later years use the year.
pub const SHORT_TAB_YEAR: i32 = 2026;

/// Title for a tab this app creates: `Sanket - Nov 2026`.
pub fn new_month_tab_name(associate: &str, work_date: NaiveDate) -> String {
    format!(
        "{} - {} {}",
        associate.trim(),
        month_abbrev(work_date),
        work_date.year()
    )
}

/// The sheet's own title for this associate and work month, if one exists.
///
/// Matching ignores case and extra spaces. A year-qualified title wins over
/// `Name - Mon`. The year-less form matches 2026 only, so next October does
/// not reuse `Sanket - Oct`.
pub fn find_associate_tab<'a>(
    titles: &'a [String],
    associate: &str,
    work_date: NaiveDate,
) -> Option<&'a str> {
    let name = collapse_spaces(associate);
    if name.is_empty() {
        return None;
    }
    let month = month_abbrev(work_date).to_ascii_lowercase();
    let long = format!("{name} - {month} {}", work_date.year());
    let short = format!("{name} - {month}");
    let mut short_hit = None;
    for title in titles {
        let folded = collapse_spaces(title);
        if folded == long {
            return Some(title.as_str());
        }
        if work_date.year() == SHORT_TAB_YEAR && folded == short {
            short_hit = Some(title.as_str());
        }
    }
    short_hit
}

/// True for `Name - Mon` or `Name - Mon YYYY`. `Tier - 1 (Oct 2026)` is not one.
pub fn is_associate_month_tab(title: &str) -> bool {
    let folded = collapse_spaces(title);
    let Some((name, rest)) = folded.split_once(" - ") else {
        return false;
    };
    if name.is_empty() {
        return false;
    }
    let mut parts = rest.split(' ');
    let Some(month) = parts.next() else {
        return false;
    };
    let year = parts.next();
    if parts.next().is_some() || !MONTHS.iter().any(|item| item.eq_ignore_ascii_case(month)) {
        return false;
    }
    match year {
        None => true,
        Some(year) => year.len() == 4 && year.chars().all(|character| character.is_ascii_digit()),
    }
}

/// Associate text as written in the tab title, before ` - `.
pub fn associate_label(title: &str) -> Option<&str> {
    let trimmed = title.trim();
    let (name, rest) = trimmed.split_once(" - ")?;
    let name = name.trim();
    if name.is_empty() || !is_associate_month_tab(title) {
        return None;
    }
    let _ = rest;
    Some(name)
}

fn collapse_spaces(value: &str) -> String {
    let mut collapsed = String::new();
    let mut pending_space = false;
    for character in value.trim().chars() {
        if character.is_whitespace() {
            if !collapsed.is_empty() {
                pending_space = true;
            }
            continue;
        }
        if pending_space {
            collapsed.push(' ');
            pending_space = false;
        }
        collapsed.push(character.to_ascii_lowercase());
    }
    collapsed
}

/// Turn `='Sanket - Oct'!$C$2:$C$999` into `Sanket - Oct!$C$2:$C$999`.
///
/// The sheet name is unquoted once. Calling the values API then quotes it a single time.
pub fn normalize_sheet_range(raw: &str) -> String {
    let raw = raw.trim().trim_start_matches('=');
    let Some((title, cells)) = raw.rsplit_once('!') else {
        return raw.to_string();
    };
    format!("{}!{}", unquote_sheet_title(title), cells.trim())
}

fn unquote_sheet_title(title: &str) -> String {
    let title = title.trim();
    if title.len() >= 2 && title.starts_with('\'') && title.ends_with('\'') {
        return title[1..title.len() - 1].replace("''", "'");
    }
    title.to_string()
}

/// How to turn a duplicated month tab back into an empty template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonthClear {
    pub delete_start: usize,
    pub delete_end: usize,
    pub blank_insert_at: usize,
    pub blank_insert_count: usize,
    pub sum_row: i64,
    pub sum_formula: String,
    pub hour_row: Option<i64>,
    pub hour_formula: Option<String>,
}

/// Drop copied task rows. Keep the header, the dropdown template, two blank rows, and the footer.
/// The SUM covers those two blank rows. The hour formula points at the SUM cell.
pub fn month_clear_plan(rows: &[Vec<String>]) -> Result<MonthClear, Error> {
    let footer = find_footer_row(rows)
        .ok_or_else(|| Error::Sheet("The previous month tab has no footer to copy.".into()))?;
    let footer_index = usize::try_from(footer - 1).map_err(|_| Error::InvalidSheetRow)?;
    if footer_index == 0 {
        return Err(Error::InvalidSheetRow);
    }
    let mut keep_from = footer_index;
    let mut blanks = 0usize;
    while keep_from > 1 && blanks < 2 && row_is_blank(&rows[keep_from - 1]) {
        keep_from -= 1;
        blanks += 1;
    }
    // Row 2 is the dropdown template. Deleting it removes Trafficking, QA, and the other choices.
    let delete_start = 2;
    let delete_end = keep_from;
    let removed = delete_end.saturating_sub(delete_start);
    let footer_after_delete = footer_index - removed;
    let blank_insert_count = 2 - blanks;
    let footer_final = footer_after_delete + blank_insert_count;
    let sum_row = i64::try_from(footer_final + 1).map_err(|_| Error::InvalidSheetRow)?;
    let last_blank_row = i64::try_from(footer_final).map_err(|_| Error::InvalidSheetRow)?;
    let hour_index = footer_index + 1;
    let had_hour = rows
        .get(hour_index)
        .is_some_and(|row| row.iter().any(|cell| cell.trim().contains("Total Hr =")));
    let hour_final = footer_final + 1;
    let hour_row = if had_hour {
        Some(i64::try_from(hour_final + 1).map_err(|_| Error::InvalidSheetRow)?)
    } else {
        None
    };
    let hour_formula = hour_row.map(|_| format!("=H{sum_row}/60"));
    Ok(MonthClear {
        delete_start,
        delete_end,
        blank_insert_at: footer_after_delete,
        blank_insert_count,
        sum_row,
        sum_formula: format!("=SUM(H2:H{last_blank_row})"),
        hour_row,
        hour_formula,
    })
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
/// so blank padding stays between the data and `Total Min =`. Row 2 stays the
/// pattern row: the first task on an empty tab is inserted at row 3, inside
/// the Mins sum, instead of pushing that pattern down. Without a footer, the
/// row goes after the last non-empty row.
pub fn insert_index(rows: &[Vec<String>]) -> usize {
    if let Some(footer) = find_footer_row(rows) {
        let footer_index = usize::try_from(footer - 1).unwrap_or(0);
        let above = &rows[..footer_index.min(rows.len())];
        let after_last = above
            .iter()
            .rposition(|row| !row_is_blank(row))
            .map(|index| index + 1)
            .unwrap_or(0);
        let index = if footer_index > 2 {
            after_last.max(2)
        } else {
            after_last
        };
        return index.min(footer_index);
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
    fn an_empty_month_tab_keeps_row_2_and_inserts_the_first_task_at_row_3() {
        let mut footer = vec![String::new(); 8];
        footer[5] = "Total Min =".to_string();
        let rows = vec![
            vec!["Date".to_string(), "Subject Line".to_string()],
            vec![String::new(); 8],
            vec![String::new(); 8],
            footer,
        ];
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

    #[test]
    fn tab_lookup_uses_the_associates_own_title_and_both_name_forms() {
        let titles = vec![
            "Sanket - Oct".to_string(),
            "  himanshu  -  oct ".to_string(),
            "Virendra - Nov 2026".to_string(),
            "Tier - 1 (Oct 2026)".to_string(),
            "Sanket - Oct 2026".to_string(),
        ];
        let october = NaiveDate::from_ymd_opt(2026, 10, 25).unwrap();
        let november = NaiveDate::from_ymd_opt(2026, 11, 2).unwrap();
        let next_october = NaiveDate::from_ymd_opt(2027, 10, 1).unwrap();
        assert_eq!(
            find_associate_tab(&titles, "Sanket ", october),
            Some("Sanket - Oct 2026")
        );
        assert_eq!(
            find_associate_tab(&titles, "Himanshu", october),
            Some("  himanshu  -  oct ")
        );
        assert_eq!(
            find_associate_tab(&titles, "Virendra", november),
            Some("Virendra - Nov 2026")
        );
        assert_eq!(find_associate_tab(&titles, "Sanket", next_october), None);
        assert_eq!(find_associate_tab(&titles, "Himanshu", november), None);
        assert!(!is_associate_month_tab("Tier - 1 (Oct 2026)"));
        assert!(is_associate_month_tab("Sanket - Oct"));
        assert_eq!(associate_label("Sanket - Oct"), Some("Sanket"));
        assert_eq!(new_month_tab_name("Sanket", november), "Sanket - Nov 2026");
    }

    #[test]
    fn clearing_a_copied_month_keeps_two_blank_rows_and_resets_the_sum() {
        let mut footer = vec![String::new(); 12];
        footer[5] = "Total Min =".into();
        footer[7] = "=SUM(H2:H11)".into();
        let mut hours = vec![String::new(); 12];
        hours[5] = "Total Hr =".into();
        hours[7] = "=H12/60".into();
        let rows = vec![
            vec!["Date".into()],
            vec![String::new(); 12],
            vec!["old task".into()],
            vec!["another".into()],
            vec![String::new(); 12],
            vec![String::new(); 12],
            footer,
            hours,
        ];
        let plan = month_clear_plan(&rows).unwrap();
        assert_eq!(plan.delete_start, 2);
        assert_eq!(plan.delete_end, 4);
        assert_eq!(plan.blank_insert_count, 0);
        assert_eq!(plan.sum_formula, "=SUM(H2:H4)");
        assert_eq!(plan.hour_formula.as_deref(), Some("=H5/60"));
    }

    #[test]
    fn a_quoted_sheet_range_keeps_the_tab_name() {
        assert_eq!(
            normalize_sheet_range("='Sanket - Oct'!$C$2:$C$999"),
            "Sanket - Oct!$C$2:$C$999"
        );
        assert_eq!(
            normalize_sheet_range("'Sanket - Oct'!$C$2:$C$999"),
            "Sanket - Oct!$C$2:$C$999"
        );
        assert_eq!(
            normalize_sheet_range("Sanket - Oct!$C$2:$C$999"),
            "Sanket - Oct!$C$2:$C$999"
        );
    }
}
