#[cfg(any(test, target_os = "windows"))]
mod file_store;
mod key;
mod manager;
mod store;

#[cfg(target_os = "windows")]
mod dpapi;
#[cfg(target_os = "macos")]
mod keychain;

pub use key::{spreadsheet_id_from_link, SecretKey};
pub use manager::{
    Credentials, SetupGap, SyncReadiness, DEFAULT_SERVICE_ACCOUNT_EMAIL, DEFAULT_SHEET_LINK,
    SHEET_SHARE_INSTRUCTIONS,
};
pub use store::{KeyStatus, SecretStore};

#[cfg(test)]
pub(crate) use key::sample_service_account_key;
#[cfg(test)]
pub(crate) use store::MemorySecretStore;

#[cfg(target_os = "windows")]
use dpapi::DpapiCipher;
#[cfg(target_os = "windows")]
use file_store::EncryptedFileStore;
#[cfg(target_os = "macos")]
use keychain::KeychainStore;

pub enum SystemSecretStore {
    #[cfg(target_os = "macos")]
    Keychain(KeychainStore),
    #[cfg(target_os = "windows")]
    Dpapi(EncryptedFileStore<DpapiCipher>),
}

impl SecretStore for SystemSecretStore {
    fn store_key(&mut self, key_json: &str) -> Result<(), crate::error::Error> {
        match self {
            #[cfg(target_os = "macos")]
            SystemSecretStore::Keychain(store) => store.store_key(key_json),
            #[cfg(target_os = "windows")]
            SystemSecretStore::Dpapi(store) => store.store_key(key_json),
        }
    }

    fn load_key(&mut self) -> Result<Option<SecretKey>, crate::error::Error> {
        match self {
            #[cfg(target_os = "macos")]
            SystemSecretStore::Keychain(store) => store.load_key(),
            #[cfg(target_os = "windows")]
            SystemSecretStore::Dpapi(store) => store.load_key(),
        }
    }

    fn delete_key(&mut self) -> Result<(), crate::error::Error> {
        match self {
            #[cfg(target_os = "macos")]
            SystemSecretStore::Keychain(store) => store.delete_key(),
            #[cfg(target_os = "windows")]
            SystemSecretStore::Dpapi(store) => store.delete_key(),
        }
    }
}

pub fn system_secret_store() -> Result<SystemSecretStore, crate::error::Error> {
    #[cfg(target_os = "macos")]
    {
        Ok(SystemSecretStore::Keychain(KeychainStore::app_default()))
    }
    #[cfg(target_os = "windows")]
    {
        let paths = crate::paths::AppPaths::for_current_user()?;
        paths.ensure()?;
        Ok(SystemSecretStore::Dpapi(EncryptedFileStore::new(
            paths.dpapi_key_file(),
            DpapiCipher,
        )))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        Err(crate::error::Error::UnsupportedPlatform)
    }
}
