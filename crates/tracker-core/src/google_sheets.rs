use chrono::{DateTime, Utc};
use jsonwebtoken::{encode, Algorithm, EncodingKey, Header};
use serde::Deserialize;
use serde_json::json;
use zeroize::Zeroizing;

use crate::auth::SHEET_SHARE_INSTRUCTIONS;
use crate::error::Error;
use crate::sheet::{is_exact_month_tab, ENTRY_ID_HEADER, TEST_SPREADSHEET_ID};
use crate::sync::SheetPort;

const SCOPE: &str = "https://www.googleapis.com/auth/spreadsheets";
const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";

/// Sheets client for the test spreadsheet. The key stays in memory and is wiped on drop.
pub struct GoogleSheet {
    spreadsheet_id: String,
    email: String,
    private_key: Zeroizing<String>,
    http: reqwest::blocking::Client,
    token: Option<AccessToken>,
}

impl std::fmt::Debug for GoogleSheet {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("GoogleSheet { redacted }")
    }
}

struct AccessToken {
    value: Zeroizing<String>,
    expires: DateTime<Utc>,
}

#[derive(Deserialize)]
struct Account {
    client_email: String,
    private_key: String,
}

#[derive(serde::Serialize)]
struct Claims<'a> {
    iss: &'a str,
    scope: &'static str,
    aud: &'static str,
    iat: i64,
    exp: i64,
}

impl GoogleSheet {
    pub fn connect(spreadsheet_id: &str, key_json: &str) -> Result<Self, Error> {
        if spreadsheet_id != TEST_SPREADSHEET_ID {
            return Err(Error::WrongSpreadsheet);
        }
        let account: Account =
            serde_json::from_str(key_json).map_err(|_| Error::InvalidServiceAccountKey)?;
        if account.client_email.trim().is_empty() || !account.private_key.contains("PRIVATE KEY") {
            return Err(Error::InvalidServiceAccountKey);
        }
        Ok(Self {
            spreadsheet_id: spreadsheet_id.to_string(),
            email: account.client_email,
            private_key: Zeroizing::new(account.private_key),
            http: reqwest::blocking::Client::builder()
                .timeout(std::time::Duration::from_secs(30))
                .build()
                .map_err(|_| Error::Sheet("The sheet connection could not be opened.".into()))?,
            token: None,
        })
    }

    fn token(&mut self) -> Result<&str, Error> {
        let fresh = self
            .token
            .as_ref()
            .is_some_and(|token| token.expires > Utc::now() + chrono::Duration::seconds(60));
        if !fresh {
            self.token = Some(self.fetch_token()?);
        }
        Ok(self
            .token
            .as_ref()
            .map(|token| token.value.as_str())
            .unwrap_or(""))
    }

    fn fetch_token(&self) -> Result<AccessToken, Error> {
        let now = Utc::now().timestamp();
        let claims = Claims {
            iss: &self.email,
            scope: SCOPE,
            aud: TOKEN_URL,
            iat: now,
            exp: now + 3600,
        };
        let key = EncodingKey::from_rsa_pem(self.private_key.as_bytes())
            .map_err(|_| Error::InvalidServiceAccountKey)?;
        let assertion = encode(&Header::new(Algorithm::RS256), &claims, &key)
            .map_err(|_| Error::InvalidServiceAccountKey)?;
        let response = self
            .http
            .post(TOKEN_URL)
            .form(&[
                ("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer"),
                ("assertion", assertion.as_str()),
            ])
            .send()
            .map_err(|_| Error::Sheet("The Google sign-in request did not complete.".into()))?;
        let status = response.status().as_u16();
        let body = response
            .text()
            .map_err(|_| Error::Sheet("The Google sign-in response could not be read.".into()))?;
        if status != 200 {
            return Err(safe_google_error(status, &body));
        }
        #[derive(Deserialize)]
        struct TokenBody {
            access_token: String,
            expires_in: i64,
        }
        let parsed: TokenBody = serde_json::from_str(&body)
            .map_err(|_| Error::Sheet("Google did not return a token.".into()))?;
        Ok(AccessToken {
            value: Zeroizing::new(parsed.access_token),
            expires: Utc::now() + chrono::Duration::seconds(parsed.expires_in.max(0)),
        })
    }

    fn sheet_id(&mut self, title: &str) -> Result<i64, Error> {
        #[derive(Deserialize)]
        struct Meta {
            sheets: Vec<SheetMeta>,
        }
        #[derive(Deserialize)]
        struct SheetMeta {
            properties: Props,
        }
        #[derive(Deserialize)]
        struct Props {
            #[serde(rename = "sheetId")]
            sheet_id: i64,
            title: String,
        }
        let meta: Meta = self.get_json(&format!(
            "https://sheets.googleapis.com/v4/spreadsheets/{}?fields=sheets.properties(sheetId,title)",
            self.spreadsheet_id
        ))?;
        meta.sheets
            .into_iter()
            .find(|sheet| sheet.properties.title == title)
            .map(|sheet| sheet.properties.sheet_id)
            .ok_or_else(|| Error::Sheet(format!("{title} is not in the sheet.")))
    }

    fn get_json<T: for<'de> Deserialize<'de>>(&mut self, url: &str) -> Result<T, Error> {
        let token = self.token()?.to_string();
        let response = self
            .http
            .get(url)
            .bearer_auth(token)
            .send()
            .map_err(|_| Error::Sheet("The sheet could not be read.".into()))?;
        let status = response.status().as_u16();
        let body = response
            .text()
            .map_err(|_| Error::Sheet("The sheet response could not be read.".into()))?;
        if status != 200 {
            return Err(safe_google_error(status, &body));
        }
        serde_json::from_str(&body)
            .map_err(|_| Error::Sheet("The sheet response was not usable.".into()))
    }

    fn values(&mut self, range: &str) -> Result<Vec<Vec<String>>, Error> {
        #[derive(Deserialize)]
        struct ValueRange {
            #[serde(default)]
            values: Vec<Vec<String>>,
        }
        let url = format!(
            "https://sheets.googleapis.com/v4/spreadsheets/{}/values/{}?valueRenderOption=FORMATTED_VALUE",
            self.spreadsheet_id,
            urlencoding::encode(&quoted(range))
        );
        let parsed: ValueRange = self.get_json(&url)?;
        Ok(parsed.values)
    }

    fn batch(&mut self, body: serde_json::Value) -> Result<(), Error> {
        let token = self.token()?.to_string();
        let response = self
            .http
            .post(format!(
                "https://sheets.googleapis.com/v4/spreadsheets/{}:batchUpdate",
                self.spreadsheet_id
            ))
            .bearer_auth(token)
            .json(&body)
            .send()
            .map_err(|_| Error::Sheet("The sheet update did not complete.".into()))?;
        let status = response.status().as_u16();
        if status == 200 {
            return Ok(());
        }
        let body = response.text().unwrap_or_default();
        Err(safe_google_error(status, &body))
    }
}

impl SheetPort for GoogleSheet {
    fn tab_titles(&mut self) -> Result<Vec<String>, Error> {
        #[derive(Deserialize)]
        struct Meta {
            sheets: Vec<SheetMeta>,
        }
        #[derive(Deserialize)]
        struct SheetMeta {
            properties: Props,
        }
        #[derive(Deserialize)]
        struct Props {
            title: String,
        }
        let meta: Meta = self.get_json(&format!(
            "https://sheets.googleapis.com/v4/spreadsheets/{}?fields=sheets.properties.title",
            self.spreadsheet_id
        ))?;
        Ok(meta
            .sheets
            .into_iter()
            .map(|sheet| sheet.properties.title)
            .collect())
    }

    fn read_grid(&mut self, title: &str) -> Result<Vec<Vec<String>>, Error> {
        self.values(&format!("{title}!A:L"))
    }

    fn insert_row(&mut self, title: &str, index: usize, values: [String; 12]) -> Result<(), Error> {
        let sheet_id = self.sheet_id(title)?;
        let start = i64::try_from(index).map_err(|_| Error::InvalidSheetRow)?;
        self.batch(json!({
            "requests": [{
                "insertDimension": {
                    "range": {
                        "sheetId": sheet_id,
                        "dimension": "ROWS",
                        "startIndex": start,
                        "endIndex": start + 1
                    },
                    "inheritFromBefore": false
                }
            }, {
                "updateCells": {
                    "range": {
                        "sheetId": sheet_id,
                        "startRowIndex": start,
                        "endRowIndex": start + 1,
                        "startColumnIndex": 0,
                        "endColumnIndex": 12
                    },
                    "rows": [{ "values": cell_values(&values) }],
                    "fields": "userEnteredValue,userEnteredFormat"
                }
            }]
        }))
    }

    fn delete_row(&mut self, title: &str, index: usize) -> Result<(), Error> {
        let sheet_id = self.sheet_id(title)?;
        let start = i64::try_from(index).map_err(|_| Error::InvalidSheetRow)?;
        self.batch(json!({
            "requests": [{
                "deleteDimension": {
                    "range": {
                        "sheetId": sheet_id,
                        "dimension": "ROWS",
                        "startIndex": start,
                        "endIndex": start + 1
                    }
                }
            }]
        }))
    }

    fn write_row(&mut self, title: &str, index: usize, values: [String; 12]) -> Result<(), Error> {
        let sheet_id = self.sheet_id(title)?;
        let start = i64::try_from(index).map_err(|_| Error::InvalidSheetRow)?;
        self.batch(json!({
            "requests": [{
                "updateCells": {
                    "range": {
                        "sheetId": sheet_id,
                        "startRowIndex": start,
                        "endRowIndex": start + 1,
                        "startColumnIndex": 0,
                        "endColumnIndex": 12
                    },
                    "rows": [{ "values": cell_values(&values) }],
                    "fields": "userEnteredValue,userEnteredFormat"
                }
            }]
        }))
    }

    fn hide_entry_id_column(&mut self, title: &str) -> Result<(), Error> {
        let sheet_id = self.sheet_id(title)?;
        self.batch(json!({
            "requests": [{
                "updateDimensionProperties": {
                    "range": {
                        "sheetId": sheet_id,
                        "dimension": "COLUMNS",
                        "startIndex": 11,
                        "endIndex": 12
                    },
                    "properties": { "hiddenByUser": true },
                    "fields": "hiddenByUser"
                }
            }]
        }))
    }

    fn ensure_entry_id_header(&mut self, title: &str) -> Result<(), Error> {
        let current = self.values(&format!("{title}!L1"))?;
        let existing = current
            .first()
            .and_then(|row| row.first())
            .map(|cell| cell.trim())
            .unwrap_or("");
        if !existing.is_empty() {
            return Ok(());
        }
        let sheet_id = self.sheet_id(title)?;
        self.batch(json!({
            "requests": [{
                "updateCells": {
                    "range": {
                        "sheetId": sheet_id,
                        "startRowIndex": 0,
                        "endRowIndex": 1,
                        "startColumnIndex": 11,
                        "endColumnIndex": 12
                    },
                    "rows": [{ "values": [{ "userEnteredValue": { "stringValue": ENTRY_ID_HEADER } }] }],
                    "fields": "userEnteredValue"
                }
            }]
        }))
    }

    fn associate_values(&mut self) -> Result<Vec<String>, Error> {
        let titles = self.tab_titles()?;
        let mut names = Vec::new();
        for title in titles.into_iter().filter(|title| is_exact_month_tab(title)) {
            for row in self.values(&format!("{title}!D:D"))? {
                if let Some(name) = row.into_iter().next() {
                    names.push(name);
                }
            }
        }
        Ok(names)
    }
}

fn cell_values(values: &[String; 12]) -> Vec<serde_json::Value> {
    values
        .iter()
        .enumerate()
        .map(|(index, value)| {
            // Column H has to be a number. A text "5" sits inside SUM(H2:H4)
            // but Sheets skips it, so the footer total never changes.
            let mut cell = if index == 7 {
                match value.parse::<i64>() {
                    Ok(minutes) => json!({ "userEnteredValue": { "numberValue": minutes } }),
                    Err(_) => json!({ "userEnteredValue": { "stringValue": value } }),
                }
            } else {
                json!({ "userEnteredValue": { "stringValue": value } })
            };
            if index == 0 || index == 4 {
                cell["userEnteredFormat"] = json!({
                    "numberFormat": { "type": "DATE", "pattern": "mm-dd-yyyy" }
                });
            }
            cell
        })
        .collect()
}

fn quoted(range: &str) -> String {
    let (title, cells) = range.rsplit_once('!').unwrap_or((range, "A:L"));
    format!("'{}'!{cells}", title.replace('\'', "''"))
}

fn safe_google_error(status: u16, body: &str) -> Error {
    if body.contains("PRIVATE KEY") || body.contains("private_key") || body.contains("access_token")
    {
        return Error::Sheet(format!("Google Sheets returned status {status}."));
    }
    #[derive(Deserialize)]
    struct Wrapped {
        error: Option<GoogleMessage>,
    }
    #[derive(Deserialize)]
    struct GoogleMessage {
        message: Option<String>,
    }
    let message = serde_json::from_str::<Wrapped>(body)
        .ok()
        .and_then(|wrapped| wrapped.error)
        .and_then(|error| error.message)
        .filter(|message| !message.contains("PRIVATE KEY"))
        .unwrap_or_else(|| format!("Google Sheets returned status {status}."));
    if status == 401 || status == 403 {
        Error::Sheet(format!("{message} {SHEET_SHARE_INSTRUCTIONS}"))
    } else {
        Error::Sheet(message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minutes_are_written_as_a_number_so_the_footer_can_sum_them() {
        let cells = cell_values(&[
            "10-25-2026".into(),
            "subject".into(),
            "Completed".into(),
            "Sanket".into(),
            "10-25-2026".into(),
            String::new(),
            "Facebook".into(),
            "5".into(),
            "QA".into(),
            String::new(),
            String::new(),
            "id".into(),
        ]);
        assert_eq!(cells[7]["userEnteredValue"]["numberValue"], 5);
        assert_eq!(cells[1]["userEnteredValue"]["stringValue"], "subject");
    }

    #[test]
    fn a_live_sheet_is_refused() {
        let error = GoogleSheet::connect("not-the-test-sheet", "{}").unwrap_err();
        assert!(matches!(error, Error::WrongSpreadsheet));
        assert!(!error.to_string().contains("not-the-test-sheet"));
    }

    #[test]
    fn a_key_without_a_private_key_is_refused_before_the_network() {
        let json = format!(
            r#"{{"client_email":"tracker@example.iam.gserviceaccount.com","private_key":"missing","type":"service_account"}}"#
        );
        let error = GoogleSheet::connect(TEST_SPREADSHEET_ID, &json).unwrap_err();
        assert!(matches!(error, Error::InvalidServiceAccountKey));
    }
}
