use std::sync::Mutex;

use tracker_core::{
    system_secret_store, AppPaths, Credentials, Database, SystemClock, SystemSecretStore, Tracker,
};

pub struct AppState {
    pub tracker: Tracker<SystemClock>,
    pub credentials: Mutex<Credentials<SystemSecretStore>>,
}

impl AppState {
    pub fn open() -> Result<Self, tracker_core::Error> {
        let paths = AppPaths::for_current_user()?;
        paths.ensure()?;
        let database = Database::open(&paths.database_file())?;
        let credentials = Credentials::new(database.clone(), system_secret_store()?);
        Ok(Self {
            tracker: Tracker::open(database),
            credentials: Mutex::new(credentials),
        })
    }
}
