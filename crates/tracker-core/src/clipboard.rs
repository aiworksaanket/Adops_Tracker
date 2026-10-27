/// Clipboard text captured when Shift+Z is pressed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedClipboard {
    /// No usable text. Open the blank form.
    Blank,
    Single(String),
    Multiple(Vec<String>),
}

/// Subjects taken from one paste, after the Multicultural filter and the cap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubjectImport {
    pub lines: Vec<String>,
    /// Set when matching lines were left out of the panel.
    pub note: Option<String>,
}

const IMPORT_CAP: usize = 20;

/// Keep subject lines that start with "Multicultural".
///
/// Lines are split on CRLF, LF, or CR, then trimmed. A line matches when the
/// trimmed text starts with that word, in any case. Exact duplicates in the
/// same paste are dropped. At most 20 lines are returned. A tab stays inside
/// its line, so a spreadsheet row is still one subject.
pub fn import_clipboard(raw: &str) -> SubjectImport {
    let without_bom = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let normalized = without_bom.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines = Vec::new();
    for line in normalized.split('\n') {
        let line = line.trim();
        if line.is_empty() || !starts_with_multicultural(line) {
            continue;
        }
        if lines.iter().any(|kept: &String| kept == line) {
            continue;
        }
        lines.push(line.to_string());
    }
    let matched = lines.len();
    if matched > IMPORT_CAP {
        lines.truncate(IMPORT_CAP);
        SubjectImport {
            lines,
            note: Some(format!("Imported {IMPORT_CAP} of {matched} lines")),
        }
    } else {
        SubjectImport { lines, note: None }
    }
}

fn starts_with_multicultural(line: &str) -> bool {
    line.len() >= "multicultural".len()
        && line
            .get(.."multicultural".len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("multicultural"))
}

/// Split copied subject lines for callers that only need the kept names.
pub fn parse_clipboard(raw: &str) -> ParsedClipboard {
    let lines = import_clipboard(raw).lines;
    match lines.len() {
        0 => ParsedClipboard::Blank,
        1 => ParsedClipboard::Single(lines.into_iter().next().expect("length is 1")),
        _ => ParsedClipboard::Multiple(lines),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_single_line_is_one_subject() {
        assert_eq!(
            import_clipboard("  Multicultural_TDA_Retail_One  "),
            SubjectImport {
                lines: vec!["Multicultural_TDA_Retail_One".to_string()],
                note: None,
            }
        );
    }

    #[test]
    fn multiple_lines_stay_in_order() {
        let copied = "\
Multicultural_One
Multicultural_Two
Multicultural_Three";
        assert_eq!(
            import_clipboard(copied).lines,
            vec![
                "Multicultural_One".to_string(),
                "Multicultural_Two".to_string(),
                "Multicultural_Three".to_string(),
            ]
        );
    }

    #[test]
    fn no_matches_import_nothing() {
        assert_eq!(
            import_clipboard("Campaign_One\nGeneral_Awareness"),
            SubjectImport {
                lines: Vec::new(),
                note: None,
            }
        );
        assert_eq!(import_clipboard(""), import_clipboard("  \n\t\n"));
    }

    #[test]
    fn mixed_text_keeps_only_matching_lines() {
        let copied = "\
Notes from the sheet
Multicultural_Keep
Other campaign
multicultural_Also
";
        assert_eq!(
            import_clipboard(copied).lines,
            vec![
                "Multicultural_Keep".to_string(),
                "multicultural_Also".to_string(),
            ]
        );
    }

    #[test]
    fn lowercase_multicultural_matches() {
        assert_eq!(
            import_clipboard("multicultural_hot_dv360").lines,
            vec!["multicultural_hot_dv360".to_string()]
        );
    }

    #[test]
    fn leading_spaces_are_ignored() {
        assert_eq!(
            import_clipboard("   \tMulticultural Name  ").lines,
            vec!["Multicultural Name".to_string()]
        );
    }

    #[test]
    fn blank_lines_are_ignored() {
        let copied = "\n\n  Multicultural_One  \n\n\nMulticultural_Two\n";
        assert_eq!(
            import_clipboard(copied).lines,
            vec![
                "Multicultural_One".to_string(),
                "Multicultural_Two".to_string(),
            ]
        );
    }

    #[test]
    fn windows_line_endings_match_line_feeds() {
        let lf = "Multicultural_One\nMulticultural_Two";
        let crlf = "Multicultural_One\r\nMulticultural_Two";
        let cr = "Multicultural_One\rMulticultural_Two";
        assert_eq!(import_clipboard(lf), import_clipboard(crlf));
        assert_eq!(import_clipboard(lf), import_clipboard(cr));
    }

    #[test]
    fn exact_duplicates_are_removed() {
        let copied = "\
Multicultural_One
Multicultural_Two
  Multicultural_One  
Multicultural_Two
multicultural_one";
        assert_eq!(
            import_clipboard(copied).lines,
            vec![
                "Multicultural_One".to_string(),
                "Multicultural_Two".to_string(),
                "multicultural_one".to_string(),
            ]
        );
    }

    #[test]
    fn more_than_twenty_lines_are_capped() {
        let copied = (1..=34)
            .map(|index| format!("Multicultural_{index}"))
            .collect::<Vec<_>>()
            .join("\n");
        let imported = import_clipboard(&copied);
        assert_eq!(imported.lines.len(), 20);
        assert_eq!(imported.lines[0], "Multicultural_1");
        assert_eq!(imported.lines[19], "Multicultural_20");
        assert_eq!(imported.note.as_deref(), Some("Imported 20 of 34 lines"));
    }

    #[test]
    fn a_tab_inside_a_matching_line_stays_one_subject() {
        assert_eq!(
            import_clipboard("Multicultural_A\tFacebook\t30\nOther\trow").lines,
            vec!["Multicultural_A\tFacebook\t30".to_string()]
        );
    }

    #[test]
    fn a_leading_bom_does_not_hide_the_name() {
        assert_eq!(
            import_clipboard("\u{feff}  Multicultural  Name  ").lines,
            vec!["Multicultural  Name".to_string()]
        );
    }
}
