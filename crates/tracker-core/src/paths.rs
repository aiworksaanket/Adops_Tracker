use std::path::PathBuf;

use crate::error::Error;

/// Per-user files. The service account key is not one of them on macOS
/// (it lives in the Keychain). On Windows the DPAPI blob is `dpapi_key_file`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    pub root: PathBuf,
}

impl AppPaths {
    pub fn for_current_user() -> Result<Self, Error> {
        Ok(Self {
            root: app_support_dir()?,
        })
    }

    pub fn from_root(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn database_file(&self) -> PathBuf {
        self.root.join("tracker.db")
    }

    pub fn dpapi_key_file(&self) -> PathBuf {
        self.root.join("service-account-key.dpapi")
    }

    pub fn ensure(&self) -> Result<(), Error> {
        std::fs::create_dir_all(&self.root)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&self.root, std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(())
    }
}

#[cfg(target_os = "windows")]
fn app_support_dir() -> Result<PathBuf, Error> {
    let appdata = std::env::var_os("APPDATA")
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "APPDATA is not set"))?;
    Ok(PathBuf::from(appdata).join("AdOpsTracker"))
}

#[cfg(target_os = "macos")]
fn app_support_dir() -> Result<PathBuf, Error> {
    let home = std::env::var_os("HOME")
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "HOME is not set"))?;
    Ok(PathBuf::from(home)
        .join("Library")
        .join("Application Support")
        .join("AdOpsTracker"))
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn app_support_dir() -> Result<PathBuf, Error> {
    Err(Error::UnsupportedPlatform)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn database_and_key_file_stay_inside_the_app_directory() {
        let paths = AppPaths::from_root("/tmp/adops-example");
        assert_eq!(
            paths.database_file(),
            PathBuf::from("/tmp/adops-example/tracker.db")
        );
        assert_eq!(
            paths.dpapi_key_file(),
            PathBuf::from("/tmp/adops-example/service-account-key.dpapi")
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_directory_is_application_support() {
        let paths = AppPaths::for_current_user().expect("home");
        let parts: Vec<_> = paths
            .root
            .components()
            .map(|component| component.as_os_str().to_string_lossy().into_owned())
            .collect();
        assert!(parts
            .windows(3)
            .any(|window| { window == ["Library", "Application Support", "AdOpsTracker"] }));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_directory_is_appdata_adops_tracker() {
        let paths = AppPaths::for_current_user().expect("appdata");
        assert_eq!(
            paths.root.file_name().and_then(|name| name.to_str()),
            Some("AdOpsTracker")
        );
        let appdata = std::env::var("APPDATA").expect("APPDATA");
        assert!(paths.root.starts_with(appdata));
    }
}
