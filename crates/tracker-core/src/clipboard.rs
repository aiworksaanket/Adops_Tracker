/// Clipboard text captured when Shift+Z is pressed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedClipboard {
    /// No usable text. Open the blank form.
    Blank,
    Single(String),
    Multiple(Vec<String>),
}

/// Split copied subject lines.
///
/// Empty lines are ignored. Surrounding whitespace is trimmed and the rest of
/// the campaign name is kept. CRLF, LF, and CR produce the same lines. A tab
/// is not a task separator: a spreadsheet row stays one subject line so each
/// cell is not saved as its own task.
pub fn parse_clipboard(raw: &str) -> ParsedClipboard {
    let without_bom = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let normalized = without_bom.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<String> = normalized
        .split('\n')
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();
    match lines.len() {
        0 => ParsedClipboard::Blank,
        1 => ParsedClipboard::Single(lines.into_iter().next().expect("length is 1")),
        _ => ParsedClipboard::Multiple(lines),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const THREE: &str = "\
Multicultural_TDA_Retail_2026_JanDec_Base_Display_PRA_Hot_DV360\n\
Multicultural_TDA_Retail_2026_JanDec_Base_Display_VTDA_Hot_DV360\n\
Multicultural_TDA_Retail_2026_JanDec_Base_Display_CEN_Hot_DV360";

    #[test]
    fn one_line_is_a_single_task() {
        assert_eq!(
            parse_clipboard("  Campaign_One  "),
            ParsedClipboard::Single("Campaign_One".to_string())
        );
    }

    #[test]
    fn blank_lines_are_ignored_and_names_are_preserved() {
        let copied = format!("\n{THREE}\n\n");
        assert_eq!(
            parse_clipboard(&copied),
            ParsedClipboard::Multiple(vec![
                "Multicultural_TDA_Retail_2026_JanDec_Base_Display_PRA_Hot_DV360".to_string(),
                "Multicultural_TDA_Retail_2026_JanDec_Base_Display_VTDA_Hot_DV360".to_string(),
                "Multicultural_TDA_Retail_2026_JanDec_Base_Display_CEN_Hot_DV360".to_string(),
            ])
        );
    }

    #[test]
    fn crlf_lf_and_cr_parse_the_same() {
        let lf = "Alpha\nBeta";
        let crlf = "Alpha\r\nBeta";
        let cr = "Alpha\rBeta";
        assert_eq!(parse_clipboard(lf), parse_clipboard(crlf));
        assert_eq!(parse_clipboard(lf), parse_clipboard(cr));
    }

    #[test]
    fn tabs_do_not_become_extra_tasks() {
        let copied = "Campaign_A\tFacebook\t30\nCampaign_B\tDV360\t15";
        assert_eq!(
            parse_clipboard(copied),
            ParsedClipboard::Multiple(vec![
                "Campaign_A\tFacebook\t30".to_string(),
                "Campaign_B\tDV360\t15".to_string(),
            ])
        );
    }

    #[test]
    fn empty_clipboard_opens_a_blank_form() {
        assert_eq!(parse_clipboard("  \n\t\n"), ParsedClipboard::Blank);
        assert_eq!(parse_clipboard(""), ParsedClipboard::Blank);
    }

    #[test]
    fn interior_spaces_and_a_leading_bom_are_handled() {
        assert_eq!(
            parse_clipboard("\u{feff}  Foo  Bar  "),
            ParsedClipboard::Single("Foo  Bar".to_string())
        );
    }
}
