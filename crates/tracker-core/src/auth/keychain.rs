//! Login Keychain storage for the service account key.
//!
//! The item is a generic password in the user's default keychain, which on
//! macOS is the login keychain. It is created by this app, so the Keychain
//! treats the app as the item's owner. The key is not written to a file.

use security_framework::passwords::{
    delete_generic_password, generic_password, set_generic_password, PasswordOptions,
};
use zeroize::Zeroize;

use crate::auth::{SecretKey, SecretStore};
use crate::error::Error;

/// `errSecItemNotFound` from the Security framework.
const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;

const SERVICE: &str = "com.adops.worktracker";
const ACCOUNT: &str = "service-account-key";

pub struct KeychainStore {
    service: String,
    account: String,
}

impl KeychainStore {
    pub fn app_default() -> Self {
        Self {
            service: SERVICE.to_string(),
            account: ACCOUNT.to_string(),
        }
    }

    pub fn new(service: impl Into<String>, account: impl Into<String>) -> Self {
        Self {
            service: service.into(),
            account: account.into(),
        }
    }
}

impl SecretStore for KeychainStore {
    fn store_key(&mut self, key_json: &str) -> Result<(), Error> {
        set_generic_password(&self.service, &self.account, key_json.as_bytes())
            .map_err(map_keychain)
    }

    fn load_key(&mut self) -> Result<Option<SecretKey>, Error> {
        let options = PasswordOptions::new_generic_password(&self.service, &self.account);
        let bytes = match generic_password(options) {
            Ok(bytes) => bytes,
            Err(err) if err.code() == ERR_SEC_ITEM_NOT_FOUND => return Ok(None),
            Err(err) => return Err(map_keychain(err)),
        };
        let secret = match String::from_utf8(bytes) {
            Ok(text) => SecretKey::new(text),
            Err(err) => {
                let mut bytes = err.into_bytes();
                bytes.zeroize();
                return Err(Error::KeyUnavailable);
            }
        };
        Ok(Some(secret))
    }

    fn delete_key(&mut self) -> Result<(), Error> {
        match delete_generic_password(&self.service, &self.account) {
            Ok(()) => Ok(()),
            Err(err) if err.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(()),
            Err(err) => Err(map_keychain(err)),
        }
    }
}

fn map_keychain(err: security_framework::base::Error) -> Error {
    Error::SecretStore {
        code: Some(err.code()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::key::sample_service_account_key;

    #[test]
    fn keychain_roundtrip_replaces_and_deletes() {
        let account = format!("test-{}", uuid::Uuid::new_v4());
        let mut store = KeychainStore::new("com.adops.worktracker.test", account);
        let _ = store.delete_key();
        assert!(store.load_key().unwrap().is_none());

        let first = sample_service_account_key("first-key-material");
        store.store_key(&first).unwrap();
        let loaded = store.load_key().unwrap().expect("stored");
        assert_eq!(loaded.expose(), first);

        let second = sample_service_account_key("second-key-material");
        store.store_key(&second).unwrap();
        let loaded = store.load_key().unwrap().expect("replaced");
        assert_eq!(loaded.expose(), second);

        store.delete_key().unwrap();
        assert!(store.load_key().unwrap().is_none());
    }
}
