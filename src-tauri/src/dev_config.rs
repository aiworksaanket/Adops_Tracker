//! Debug-only local setup. Release builds do not compile this module.
//!
//! The email, sheet link, and key path are read from `~/.adops-test/config.json`.
//! None of those values are written in source.

use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use zeroize::Zeroize;

use tracker_core::KeyStatus;

use crate::state::AppState;

pub fn apply_if_settings_empty(state: &AppState) {
    let Some(config) = load_config() else {
        return;
    };
    let (email_missing, link_missing, key_missing) = settings_gaps(state);
    if !email_missing && !link_missing && !key_missing {
        return;
    }
    let mut key_json = if key_missing {
        match fs::read_to_string(&config.key_path) {
            Ok(text) => text,
            Err(_) => {
                eprintln!("Dev config key file could not be read.");
                return;
            }
        }
    } else {
        String::new()
    };
    let saved = {
        let Ok(mut credentials) = state.credentials.lock() else {
            key_json.zeroize();
            eprintln!("Dev config could not be applied.");
            return;
        };
        let connection = if email_missing || link_missing {
            credentials.save_connection(&config.email, &config.sheet_link)
        } else {
            Ok(())
        };
        let key = if key_missing {
            credentials.store_key(&key_json)
        } else {
            Ok(())
        };
        connection.and(key)
    };
    key_json.zeroize();
    if let Err(error) = saved {
        eprintln!("Dev config could not be applied: {error}");
    }
}

fn settings_gaps(state: &AppState) -> (bool, bool, bool) {
    let Ok(mut credentials) = state.credentials.lock() else {
        return (true, true, true);
    };
    let email_missing = credentials
        .service_account_email()
        .ok()
        .flatten()
        .filter(|email| !email.trim().is_empty())
        .is_none();
    let link_missing = credentials
        .sheet_link()
        .ok()
        .flatten()
        .filter(|link| !link.trim().is_empty())
        .is_none();
    let key_missing = credentials.key_status().ok() != Some(KeyStatus::Available);
    (email_missing, link_missing, key_missing)
}

struct DevConfig {
    email: String,
    sheet_link: String,
    key_path: PathBuf,
}

fn load_config() -> Option<DevConfig> {
    let path = config_path()?;
    let text = fs::read_to_string(path).ok()?;
    parse_config(&text)
}

fn config_path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".adops-test").join("config.json"))
}

#[derive(Deserialize)]
struct DevConfigFile {
    service_account_email: String,
    sheet_link: String,
    key_path: String,
}

fn parse_config(text: &str) -> Option<DevConfig> {
    let parsed: DevConfigFile = serde_json::from_str(text).ok()?;
    let email = parsed.service_account_email.trim().to_string();
    let sheet_link = parsed.sheet_link.trim().to_string();
    let key_path = expand_home(parsed.key_path.trim());
    if email.is_empty() || sheet_link.is_empty() || key_path.as_os_str().is_empty() {
        return None;
    }
    Some(DevConfig {
        email,
        sheet_link,
        key_path,
    })
}

fn expand_home(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            return Path::new(&home).join(rest);
        }
    }
    PathBuf::from(path)
}

#[cfg(test)]
mod tests {
    use super::{expand_home, parse_config};

    #[test]
    fn config_reads_the_three_fields_and_expands_the_key_path() {
        let home = std::env::var("HOME").expect("home");
        let parsed = parse_config(
            r#"{
                "service_account_email": " tracker@example.iam.gserviceaccount.com ",
                "sheet_link": " https://docs.google.com/spreadsheets/d/abc/edit ",
                "key_path": "~/keys/example.json"
            }"#,
        )
        .expect("config");
        assert_eq!(parsed.email, "tracker@example.iam.gserviceaccount.com");
        assert_eq!(
            parsed.sheet_link,
            "https://docs.google.com/spreadsheets/d/abc/edit"
        );
        assert_eq!(parsed.key_path, expand_home("~/keys/example.json"));
        assert!(parsed.key_path.starts_with(&home));
    }

    #[test]
    fn a_config_without_the_three_fields_is_ignored() {
        assert!(parse_config(r#"{"service_account_email":"a@b.com"}"#).is_none());
    }
}
