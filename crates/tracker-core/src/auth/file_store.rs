use std::fs;
use std::path::{Path, PathBuf};

use zeroize::Zeroize;

use crate::auth::{SecretKey, SecretStore};
use crate::error::Error;

pub(crate) trait BlobCipher {
    fn protect(&self, plaintext: &[u8]) -> Result<Vec<u8>, Error>;
    fn unprotect(&self, blob: &[u8]) -> Result<Vec<u8>, Error>;
}

pub struct EncryptedFileStore<C> {
    path: PathBuf,
    cipher: C,
}

impl<C> EncryptedFileStore<C> {
    pub fn new(path: PathBuf, cipher: C) -> Self {
        Self { path, cipher }
    }
}

impl<C: BlobCipher> SecretStore for EncryptedFileStore<C> {
    fn store_key(&mut self, key_json: &str) -> Result<(), Error> {
        let mut protected = self.cipher.protect(key_json.as_bytes())?;
        if contains_exact(&protected, key_json.as_bytes()) {
            protected.zeroize();
            return Err(Error::SecretStore { code: None });
        }
        let write_result = atomic_write(&self.path, &protected);
        protected.zeroize();
        write_result
    }

    fn load_key(&mut self) -> Result<Option<SecretKey>, Error> {
        if !self.path.exists() {
            return Ok(None);
        }
        let blob = fs::read(&self.path)?;
        if blob.is_empty() {
            return Err(Error::KeyUnavailable);
        }
        let plain = self
            .cipher
            .unprotect(&blob)
            .map_err(|_| Error::KeyUnavailable)?;
        let secret = match String::from_utf8(plain) {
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
        if self.path.exists() {
            fs::remove_file(&self.path)?;
        }
        Ok(())
    }
}

fn contains_exact(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let tmp = path.with_extension("tmp");
    let write_result = (|| -> Result<(), Error> {
        let mut file = fs::File::create(&tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        use std::io::Write;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::key::sample_service_account_key;

    struct XorCipher;

    impl BlobCipher for XorCipher {
        fn protect(&self, plaintext: &[u8]) -> Result<Vec<u8>, Error> {
            Ok(plaintext.iter().map(|byte| byte ^ 0xA5).collect())
        }

        fn unprotect(&self, blob: &[u8]) -> Result<Vec<u8>, Error> {
            self.protect(blob)
        }
    }

    struct IdentityCipher;

    impl BlobCipher for IdentityCipher {
        fn protect(&self, plaintext: &[u8]) -> Result<Vec<u8>, Error> {
            Ok(plaintext.to_vec())
        }

        fn unprotect(&self, blob: &[u8]) -> Result<Vec<u8>, Error> {
            Ok(blob.to_vec())
        }
    }

    #[test]
    fn file_store_roundtrip_does_not_write_plaintext() {
        let dir = std::env::temp_dir().join(format!("adops-file-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("service-account-key.dpapi");
        let mut store = EncryptedFileStore::new(path.clone(), XorCipher);
        let key = sample_service_account_key("PRIVATE_KEY_MATERIAL_SHOULD_NOT_LEAK");
        store.store_key(&key).unwrap();
        let on_disk = fs::read(&path).unwrap();
        assert!(!contains_exact(&on_disk, key.as_bytes()));
        let loaded = store.load_key().unwrap().expect("stored");
        assert_eq!(loaded.expose(), key);
        store.delete_key().unwrap();
        assert!(store.load_key().unwrap().is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn plaintext_cipher_is_refused() {
        let dir = std::env::temp_dir().join(format!("adops-plain-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("service-account-key.dpapi");
        let mut store = EncryptedFileStore::new(path.clone(), IdentityCipher);
        let key = sample_service_account_key("PRIVATE_KEY_MATERIAL_SHOULD_NOT_LEAK");
        assert!(store.store_key(&key).is_err());
        assert!(!path.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
