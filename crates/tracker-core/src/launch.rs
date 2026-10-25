/// A clean launch opens Settings until the associate name and the key are
/// saved. The test sheet link and service account email are filled in by
/// default and can be changed. Surrounding whitespace does not count as a
/// saved value.
pub fn launch_needs_settings(
    associate: Option<&str>,
    email: Option<&str>,
    sheet_link: Option<&str>,
    key_available: bool,
) -> bool {
    blank(associate) || blank(email) || blank(sheet_link) || !key_available
}

fn blank(value: Option<&str>) -> bool {
    value.map(str::trim).is_none_or(str::is_empty)
}

#[cfg(test)]
mod tests {
    use super::launch_needs_settings;

    #[test]
    fn a_clean_machine_opens_settings() {
        assert!(launch_needs_settings(None, None, None, false));
    }

    #[test]
    fn a_name_alone_still_opens_settings() {
        assert!(launch_needs_settings(Some("Sanket"), None, None, false));
    }

    #[test]
    fn email_and_the_sheet_link_without_a_key_still_open_settings() {
        assert!(launch_needs_settings(
            Some("Sanket"),
            Some("tracker@example.iam.gserviceaccount.com"),
            Some("https://docs.google.com/spreadsheets/d/abc/edit"),
            false
        ));
    }

    #[test]
    fn whitespace_does_not_count_as_saved() {
        assert!(launch_needs_settings(
            Some("  "),
            Some(" "),
            Some("\n"),
            true
        ));
    }

    #[test]
    fn all_four_saved_values_skip_the_setup_screen() {
        assert!(!launch_needs_settings(
            Some(" Sanket "),
            Some(" tracker@example.iam.gserviceaccount.com "),
            Some(" https://docs.google.com/spreadsheets/d/abc/edit "),
            true
        ));
    }
}
