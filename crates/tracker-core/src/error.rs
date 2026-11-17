use std::fmt;

/// Shown when the token or sheet call never gets a response. Not a sign-in or month-tab failure.
pub const GOOGLE_UNREACHABLE: &str = "Google could not be reached. Saved tasks stay on this PC and will sync when the connection works.";

/// Failures a person can be shown. Display text never includes key material.
#[derive(Debug)]
pub enum Error {
    Database(rusqlite::Error),
    Io(std::io::Error),
    DatabasePoisoned,
    CorruptDatabase,
    UnsupportedDatabaseVersion(i64),
    UnsupportedPlatform,
    Validation(crate::validation::ValidationFailure),
    MissingAssociate,
    NothingToSave,
    EntryNotFound,
    EntryNotPending,
    InvalidSheetRow,
    InvalidEmail,
    InvalidSheetLink,
    InvalidServiceAccountKey,
    KeyUnavailable,
    /// The configured spreadsheet is not the test sheet.
    WrongSpreadsheet,
    /// A sheet call failed. The text is safe to show; it never includes key material.
    Sheet(String),
    /// OS secure-storage failure. `code` is a numeric status, never key bytes.
    SecretStore {
        code: Option<i32>,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Database(_) | Error::CorruptDatabase => {
                write!(f, "The local database could not be read or updated.")
            }
            Error::Io(_) => write!(f, "A local file could not be read or written."),
            Error::DatabasePoisoned => write!(f, "The local database lock was lost."),
            Error::UnsupportedDatabaseVersion(_) => write!(
                f,
                "The local database was created by a newer version of AdOps Work Tracker."
            ),
            Error::UnsupportedPlatform => {
                write!(f, "AdOps Work Tracker runs on Windows and macOS.")
            }
            Error::Validation(failure) => write!(f, "{failure}"),
            Error::MissingAssociate => write!(f, "Associate name is not configured."),
            Error::NothingToSave => write!(f, "There are no tasks to save."),
            Error::EntryNotFound => write!(f, "That entry is not in the local history."),
            Error::EntryNotPending => write!(f, "That entry is not waiting to sync."),
            Error::InvalidSheetRow => write!(f, "The sheet row number is not valid."),
            Error::InvalidEmail => write!(f, "Enter the service account email."),
            Error::InvalidSheetLink => write!(f, "Paste a Google Sheets link."),
            Error::InvalidServiceAccountKey => write!(
                f,
                "The service account key must be JSON for a Google service account, including a private key and client email."
            ),
            Error::KeyUnavailable => write!(
                f,
                "The saved service account key is missing or cannot be decrypted. Enter it again."
            ),
            Error::WrongSpreadsheet => write!(
                f,
                "Sync is limited to the test sheet until you switch."
            ),
            Error::Sheet(message) => write!(f, "{message}"),
            Error::SecretStore { code } => match code {
                Some(code) => write!(
                    f,
                    "The service account key could not be stored securely (status {code})."
                ),
                None => write!(f, "The service account key could not be stored securely."),
            },
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Database(err) => Some(err),
            Error::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<rusqlite::Error> for Error {
    fn from(value: rusqlite::Error) -> Self {
        Error::Database(value)
    }
}

impl From<std::io::Error> for Error {
    fn from(value: std::io::Error) -> Self {
        Error::Io(value)
    }
}

/// Google Sheets read or write quota. These calls must stop until the minute resets.
pub fn is_sheet_quota(message: &str) -> bool {
    let folded = message.to_ascii_lowercase();
    folded.contains("quota exceeded")
        || folded.contains("rate limit exceeded")
        || folded.contains("ratelimitexceeded")
        || folded.contains("resource_exhausted")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quota_messages_are_recognized() {
        assert!(is_sheet_quota(
            "Quota exceeded for quota metric 'Read requests' and limit 'Read requests per minute per user'"
        ));
        assert!(is_sheet_quota(
            "Quota exceeded for quota metric 'Write requests' and limit 'Write requests per minute per user'"
        ));
        assert!(!is_sheet_quota("The sheet row number is not valid."));
    }
}
