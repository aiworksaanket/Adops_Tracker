use zeroize::Zeroize;

use crate::auth::key::{parse_service_account_email, validate_service_account_key};
use crate::auth::{spreadsheet_id_from_link, KeyStatus, SecretKey, SecretStore};
use crate::db::Database;
use crate::error::Error;

/// Shown during setup, and again when Google returns a permission error.
pub const SHEET_SHARE_INSTRUCTIONS: &str = "Share the Google Sheet with the service account email as Editor. The app cannot write to the sheet until that share is in place.";

/// Filled in on a clean install. The user can change either value in Settings.
pub const DEFAULT_SERVICE_ACCOUNT_EMAIL: &str =
    "searchtest@searchtest-511520.iam.gserviceaccount.com";

/// The test sheet. Sync still refuses any other spreadsheet id.
pub const DEFAULT_SHEET_LINK: &str =
    "https://docs.google.com/spreadsheets/d/1aMmpasd-bkrd7Clrtd5hHcbTkIqnOcDj1QY_N0p5PTI/edit?usp=sharing";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupGap {
    ServiceAccountEmail,
    SheetLink,
    Key,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncReadiness {
    pub ready: bool,
    pub gaps: Vec<SetupGap>,
}

pub struct Credentials<S> {
    db: Database,
    store: S,
}

impl<S: SecretStore> Credentials<S> {
    pub fn new(db: Database, store: S) -> Self {
        Self { db, store }
    }

    /// Fill a missing email or sheet link with the test-sheet defaults.
    pub fn apply_defaults(&self) -> Result<(), Error> {
        if self
            .service_account_email()?
            .filter(|email| !email.trim().is_empty())
            .is_none()
        {
            self.db
                .set_service_account_email(DEFAULT_SERVICE_ACCOUNT_EMAIL)?;
        }
        if self
            .sheet_link()?
            .filter(|link| !link.trim().is_empty())
            .is_none()
        {
            self.db.set_sheet_link(DEFAULT_SHEET_LINK)?;
        }
        Ok(())
    }

    /// There is no login. The user pastes their service account email and sheet link.
    pub fn save_connection(&self, email: &str, sheet_link: &str) -> Result<(), Error> {
        let email = parse_service_account_email(email)?;
        let sheet_link = sheet_link.trim();
        if sheet_link.is_empty() || spreadsheet_id_from_link(sheet_link).is_none() {
            return Err(Error::InvalidSheetLink);
        }
        self.db.set_connection(&email, sheet_link)
    }

    /// Encrypt and store the key. A later call replaces it. The JSON is not written to SQLite.
    pub fn store_key(&mut self, key_json: &str) -> Result<(), Error> {
        let mut validated = validate_service_account_key(key_json)?;
        let result = self.store.store_key(&validated);
        validated.zeroize();
        result
    }

    pub fn load_key(&mut self) -> Result<SecretKey, Error> {
        match self.store.load_key()? {
            Some(key) => Ok(key),
            None => Err(Error::KeyUnavailable),
        }
    }

    pub fn key_status(&mut self) -> Result<KeyStatus, Error> {
        match self.store.load_key() {
            Ok(Some(_)) => Ok(KeyStatus::Available),
            Ok(None) => Ok(KeyStatus::Missing),
            Err(Error::KeyUnavailable) => Ok(KeyStatus::Undecryptable),
            Err(err) => Err(err),
        }
    }

    /// True when the key has not been saved, or the saved key cannot be decrypted.
    pub fn key_prompt_required(&mut self) -> Result<bool, Error> {
        Ok(self.key_status()? != KeyStatus::Available)
    }

    pub fn readiness(&mut self) -> Result<SyncReadiness, Error> {
        let mut gaps = Vec::new();
        if self
            .db
            .service_account_email()?
            .filter(|email| parse_service_account_email(email).is_ok())
            .is_none()
        {
            gaps.push(SetupGap::ServiceAccountEmail);
        }
        if self
            .db
            .sheet_link()?
            .as_deref()
            .and_then(spreadsheet_id_from_link)
            .is_none()
        {
            gaps.push(SetupGap::SheetLink);
        }
        if self.key_status()? != KeyStatus::Available {
            gaps.push(SetupGap::Key);
        }
        Ok(SyncReadiness {
            ready: gaps.is_empty(),
            gaps,
        })
    }

    pub fn service_account_email(&self) -> Result<Option<String>, Error> {
        self.db.service_account_email()
    }

    pub fn sheet_link(&self) -> Result<Option<String>, Error> {
        self.db.sheet_link()
    }

    pub fn spreadsheet_id(&self) -> Result<Option<String>, Error> {
        Ok(self
            .db
            .sheet_link()?
            .as_deref()
            .and_then(spreadsheet_id_from_link))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::key::sample_service_account_key;
    use crate::auth::store::MemorySecretStore;

    const LINK: &str = "https://docs.google.com/spreadsheets/d/1aMmpasd-bkrd7Clrtd5hHcbTkIqnOcDj1QY_N0p5PTI/edit?usp=sharing";

    fn credentials() -> Credentials<MemorySecretStore> {
        Credentials::new(
            Database::open_in_memory().unwrap(),
            MemorySecretStore::new(),
        )
    }

    #[test]
    fn connect_without_login_and_do_not_ask_for_the_key_again() {
        let mut credentials = credentials();
        assert!(credentials.key_prompt_required().unwrap());
        assert!(!credentials.readiness().unwrap().ready);

        credentials
            .save_connection("tracker@example.iam.gserviceaccount.com", LINK)
            .unwrap();
        let key = sample_service_account_key("stored-once");
        credentials.store_key(&key).unwrap();

        assert!(!credentials.key_prompt_required().unwrap());
        let readiness = credentials.readiness().unwrap();
        assert!(readiness.ready);
        assert!(readiness.gaps.is_empty());
        assert_eq!(credentials.load_key().unwrap().expose(), key);

        let mut restarted = Credentials::new(credentials.db.clone(), credentials.store);
        assert!(!restarted.key_prompt_required().unwrap());
        assert_eq!(restarted.load_key().unwrap().expose(), key);
    }

    #[test]
    fn a_non_gmail_address_is_accepted() {
        let credentials = credentials();
        credentials
            .save_connection("ops@company.com", LINK)
            .unwrap();
        assert_eq!(
            credentials.service_account_email().unwrap().as_deref(),
            Some("ops@company.com")
        );
    }

    #[test]
    fn missing_pieces_block_sync_and_an_invalid_key_is_not_stored() {
        let mut credentials = credentials();
        let readiness = credentials.readiness().unwrap();
        assert_eq!(
            readiness.gaps,
            vec![
                SetupGap::ServiceAccountEmail,
                SetupGap::SheetLink,
                SetupGap::Key
            ]
        );

        let marker = "PRIVATE_KEY_MATERIAL_SHOULD_NOT_LEAK";
        let bad = format!(r#"{{"type":"service_account","private_key":"{marker}"}}"#);
        let error = credentials.store_key(&bad).expect_err("invalid");
        let rendered = error.to_string();
        assert!(!rendered.contains(marker));
        assert!(credentials.load_key().is_err());

        let keys = credentials.db.setting_keys().unwrap();
        assert!(keys
            .iter()
            .all(|key| key != "service_account_key" && key != "private_key"));
    }

    #[test]
    fn undecryptable_key_asks_again() {
        let db = Database::open_in_memory().unwrap();
        let mut credentials = Credentials::new(db, MemorySecretStore::fail_loads());
        assert_eq!(credentials.key_status().unwrap(), KeyStatus::Undecryptable);
        assert!(credentials.key_prompt_required().unwrap());
        assert!(credentials
            .readiness()
            .unwrap()
            .gaps
            .contains(&SetupGap::Key));
    }

    #[test]
    fn share_instructions_name_the_editor_step() {
        assert!(SHEET_SHARE_INSTRUCTIONS.contains("Editor"));
        assert!(SHEET_SHARE_INSTRUCTIONS.contains("service account"));
    }
}
