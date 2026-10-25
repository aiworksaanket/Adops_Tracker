use crate::auth::SecretKey;
use crate::error::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyStatus {
    Missing,
    Available,
    Undecryptable,
}

pub trait SecretStore {
    fn store_key(&mut self, key_json: &str) -> Result<(), Error>;
    fn load_key(&mut self) -> Result<Option<SecretKey>, Error>;
    fn delete_key(&mut self) -> Result<(), Error>;
}

#[cfg(test)]
pub struct MemorySecretStore {
    value: Option<String>,
    fail_load: bool,
}

#[cfg(test)]
impl MemorySecretStore {
    pub fn new() -> Self {
        Self {
            value: None,
            fail_load: false,
        }
    }

    pub fn fail_loads() -> Self {
        Self {
            value: Some("stored".to_string()),
            fail_load: true,
        }
    }
}

#[cfg(test)]
impl SecretStore for MemorySecretStore {
    fn store_key(&mut self, key_json: &str) -> Result<(), Error> {
        self.value = Some(key_json.to_string());
        self.fail_load = false;
        Ok(())
    }

    fn load_key(&mut self) -> Result<Option<SecretKey>, Error> {
        if self.fail_load {
            return Err(Error::KeyUnavailable);
        }
        Ok(self.value.clone().map(SecretKey::new))
    }

    fn delete_key(&mut self) -> Result<(), Error> {
        self.value = None;
        Ok(())
    }
}
