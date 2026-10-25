use std::fmt;

use zeroize::Zeroize;

use crate::error::Error;

/// Service account key JSON. Debug output is redacted, and the bytes are
/// cleared when this value is dropped.
pub struct SecretKey {
    value: String,
}

impl SecretKey {
    pub(crate) fn new(value: String) -> Self {
        Self { value }
    }

    /// Borrow the key for an in-memory Google API client. Do not log this.
    pub fn expose(&self) -> &str {
        &self.value
    }
}

impl Drop for SecretKey {
    fn drop(&mut self) {
        self.value.zeroize();
    }
}

impl fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretKey([redacted])")
    }
}

/// Accept any Google account address. An `@gmail.com` address is not required.
pub fn parse_service_account_email(email: &str) -> Result<String, Error> {
    let email = email.trim();
    let Some((local, domain)) = email.split_once('@') else {
        return Err(Error::InvalidEmail);
    };
    if local.is_empty()
        || domain.is_empty()
        || domain.starts_with('.')
        || email.chars().any(char::is_whitespace)
        || email.matches('@').count() != 1
    {
        return Err(Error::InvalidEmail);
    }
    Ok(email.to_string())
}

pub fn spreadsheet_id_from_link(link: &str) -> Option<String> {
    let link = link.trim();
    let rest = link
        .strip_prefix("https://docs.google.com/spreadsheets/d/")
        .or_else(|| link.strip_prefix("http://docs.google.com/spreadsheets/d/"))?;
    let id: String = rest
        .chars()
        .take_while(|character| {
            character.is_ascii_alphanumeric() || *character == '-' || *character == '_'
        })
        .collect();
    if id.is_empty() {
        None
    } else {
        Some(id)
    }
}

pub fn validate_service_account_key(json: &str) -> Result<String, Error> {
    let trimmed = json.trim();
    let value: serde_json::Value =
        serde_json::from_str(trimmed).map_err(|_| Error::InvalidServiceAccountKey)?;
    let Some(object) = value.as_object() else {
        return Err(Error::InvalidServiceAccountKey);
    };
    let type_ok = object.get("type").and_then(|item| item.as_str()) == Some("service_account");
    let private_key = object
        .get("private_key")
        .and_then(|item| item.as_str())
        .unwrap_or("");
    let client_email = object
        .get("client_email")
        .and_then(|item| item.as_str())
        .unwrap_or("");
    if !type_ok || private_key.is_empty() || client_email.is_empty() {
        return Err(Error::InvalidServiceAccountKey);
    }
    Ok(trimmed.to_string())
}

#[cfg(test)]
pub(crate) fn sample_service_account_key(private_key: &str) -> String {
    format!(
        r#"{{"type":"service_account","client_email":"tracker@example.iam.gserviceaccount.com","private_key":"{private_key}"}}"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn email_accepts_non_gmail_and_service_accounts() {
        assert_eq!(
            parse_service_account_email("  ops@company.com ").expect("ops"),
            "ops@company.com"
        );
        assert_eq!(
            parse_service_account_email("tracker@example.iam.gserviceaccount.com").expect("sa"),
            "tracker@example.iam.gserviceaccount.com"
        );
        assert!(parse_service_account_email("not-an-email").is_err());
        assert!(parse_service_account_email("@gmail.com").is_err());
        assert!(parse_service_account_email("a@b c.com").is_err());
    }

    #[test]
    fn sheet_link_parser_reads_the_test_tracker_id() {
        let link = "https://docs.google.com/spreadsheets/d/1aMmpasd-bkrd7Clrtd5hHcbTkIqnOcDj1QY_N0p5PTI/edit?usp=sharing";
        assert_eq!(
            spreadsheet_id_from_link(link).as_deref(),
            Some("1aMmpasd-bkrd7Clrtd5hHcbTkIqnOcDj1QY_N0p5PTI")
        );
        assert_eq!(spreadsheet_id_from_link("https://example.com/sheet"), None);
    }

    #[test]
    fn invalid_key_error_does_not_echo_the_key() {
        let marker = "PRIVATE_KEY_MATERIAL_SHOULD_NOT_LEAK";
        let bad = format!(r#"{{"type":"service_account","private_key":"{marker}"}}"#);
        let error = validate_service_account_key(&bad).expect_err("missing client_email");
        let rendered = format!("{error} {error:?}");
        assert!(!rendered.contains(marker));
    }

    #[test]
    fn secret_key_debug_is_redacted() {
        let secret = SecretKey::new(sample_service_account_key("hidden-value"));
        let rendered = format!("{secret:?}");
        assert_eq!(rendered, "SecretKey([redacted])");
        assert!(!rendered.contains("hidden-value"));
        assert!(secret.expose().contains("hidden-value"));
    }
}
