use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use jsonwebtoken::{encode, Algorithm, EncodingKey, Header};
use serde::Deserialize;
use serde_json::json;
use zeroize::Zeroizing;

use crate::auth::SHEET_SHARE_INSTRUCTIONS;
use crate::error::{Error, GOOGLE_UNREACHABLE};
use crate::model::{Platform, TaskType};
use crate::sheet::{
    find_footer_row, is_associate_month_tab, month_clear_plan, normalize_sheet_range, RowTemplate,
    SheetCell,
    ENTRY_ID_HEADER, MINS_COLUMN_INDEX, TEST_SPREADSHEET_ID,
};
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
    /// One metadata read serves every tab title and sheet id in this pass.
    tabs: Option<Vec<SheetTab>>,
    grids: HashMap<String, Vec<Vec<String>>>,
    formula_grids: HashMap<String, Vec<Vec<String>>>,
    entry_ids: HashMap<String, Vec<String>>,
    templates: HashMap<String, RowTemplate>,
    /// Tabs whose Entry ID header and hidden column were already prepared.
    layout_ready: HashSet<String>,
}

struct SheetTab {
    id: i64,
    title: String,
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
                .timeout(std::time::Duration::from_secs(15))
                .build()
                .map_err(|_| Error::Sheet("The sheet connection could not be opened.".into()))?,
            token: None,
            tabs: None,
            grids: HashMap::new(),
            formula_grids: HashMap::new(),
            entry_ids: HashMap::new(),
            templates: HashMap::new(),
            layout_ready: HashSet::new(),
        })
    }

    fn load_tabs(&mut self) -> Result<(), Error> {
        if self.tabs.is_some() {
            return Ok(());
        }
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
        self.tabs = Some(
            meta.sheets
                .into_iter()
                .map(|sheet| SheetTab {
                    id: sheet.properties.sheet_id,
                    title: sheet.properties.title,
                })
                .collect(),
        );
        Ok(())
    }

    fn forget_rows(&mut self, title: &str) {
        self.grids.remove(title);
        self.formula_grids.remove(title);
        self.entry_ids.remove(title);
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
            .map_err(|_| Error::Sheet(GOOGLE_UNREACHABLE.into()))?;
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
        self.load_tabs()?;
        self.tabs
            .as_ref()
            .and_then(|tabs| tabs.iter().find(|tab| tab.title == title).map(|tab| tab.id))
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
        self.rendered_values(range, "FORMATTED_VALUE")
    }

    fn formulas(&mut self, title: &str) -> Result<Vec<Vec<String>>, Error> {
        if let Some(grid) = self.formula_grids.get(title) {
            return Ok(grid.clone());
        }
        let grid = self.rendered_values(&format!("{title}!A:L"), "FORMULA")?;
        self.formula_grids.insert(title.to_string(), grid.clone());
        Ok(grid)
    }

    fn rendered_values(
        &mut self,
        range: &str,
        render: &str,
    ) -> Result<Vec<Vec<String>>, Error> {
        #[derive(Deserialize)]
        struct ValueRange {
            #[serde(default)]
            values: Vec<Vec<serde_json::Value>>,
        }
        let url = format!(
            "https://sheets.googleapis.com/v4/spreadsheets/{}/values/{}?valueRenderOption={render}",
            self.spreadsheet_id,
            urlencoding::encode(&quoted(range))
        );
        let parsed: ValueRange = self.get_json(&url)?;
        Ok(rows_from_values(parsed.values))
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

    fn dropdown_options(&mut self, cell: &serde_json::Value) -> Result<Vec<String>, Error> {
        let condition = &cell["dataValidation"]["condition"];
        match condition["type"].as_str() {
            Some("ONE_OF_LIST") => Ok(condition["values"]
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| item["userEnteredValue"].as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default()),
            Some("ONE_OF_RANGE") => {
                let raw = condition["values"][0]["userEnteredValue"]
                    .as_str()
                    .unwrap_or("")
                    .trim();
                if raw.is_empty() {
                    return Ok(Vec::new());
                }
                let range = normalize_sheet_range(raw);
                let rows = match self.values(&range) {
                    Ok(rows) => rows,
                    Err(_) => return Ok(Vec::new()),
                };
                Ok(rows
                    .into_iter()
                    .filter_map(|row| row.into_iter().next())
                    .filter(|value| !value.trim().is_empty())
                    .collect())
            }
            _ => Ok(Vec::new()),
        }
    }

    fn write_user_entered(
        &mut self,
        title: &str,
        row_number: i64,
        values: &[SheetCell; 12],
    ) -> Result<(), Error> {
        let range = quoted(&format!("{title}!A{row_number}:L{row_number}"));
        let token = self.token()?.to_string();
        let response = self
            .http
            .put(format!(
                "https://sheets.googleapis.com/v4/spreadsheets/{}/values/{}?valueInputOption=USER_ENTERED",
                self.spreadsheet_id,
                urlencoding::encode(&range)
            ))
            .bearer_auth(token)
            .json(&json!({
                "range": range,
                "majorDimension": "ROWS",
                "values": [user_entered_values(values)]
            }))
            .send()
            .map_err(|_| Error::Sheet("The sheet update did not complete.".into()))?;
        let status = response.status().as_u16();
        if status == 200 {
            return Ok(());
        }
        let body = response.text().unwrap_or_default();
        Err(safe_google_error(status, &body))
    }

    fn clear_copied_rows(&mut self, title: &str) -> Result<(), Error> {
        let rows = self.values(&format!("{title}!A:L"))?;
        let plan = month_clear_plan(&rows)?;
        let sheet_id = self.sheet_id(title)?;
        let mut requests = Vec::new();
        if plan.delete_end > plan.delete_start {
            let start = i64::try_from(plan.delete_start).map_err(|_| Error::InvalidSheetRow)?;
            let end = i64::try_from(plan.delete_end).map_err(|_| Error::InvalidSheetRow)?;
            requests.push(json!({
                "deleteDimension": {
                    "range": {
                        "sheetId": sheet_id,
                        "dimension": "ROWS",
                        "startIndex": start,
                        "endIndex": end
                    }
                }
            }));
        }
        if plan.blank_insert_count > 0 {
            let start = i64::try_from(plan.blank_insert_at).map_err(|_| Error::InvalidSheetRow)?;
            let count =
                i64::try_from(plan.blank_insert_count).map_err(|_| Error::InvalidSheetRow)?;
            requests.push(json!({
                "insertDimension": {
                    "range": {
                        "sheetId": sheet_id,
                        "dimension": "ROWS",
                        "startIndex": start,
                        "endIndex": start + count
                    },
                    "inheritFromBefore": false
                }
            }));
        }
        if !requests.is_empty() {
            self.batch(json!({ "requests": requests }))?;
        }
        self.write_formula(title, plan.sum_row, &plan.sum_formula)?;
        if let (Some(row), Some(formula)) = (plan.hour_row, plan.hour_formula.as_deref()) {
            self.write_formula(title, row, formula)?;
        }
        self.forget_rows(title);
        Ok(())
    }

    fn write_formula(&mut self, title: &str, row_number: i64, formula: &str) -> Result<(), Error> {
        let range = quoted(&format!("{title}!H{row_number}"));
        let token = self.token()?.to_string();
        let response = self
            .http
            .put(format!(
                "https://sheets.googleapis.com/v4/spreadsheets/{}/values/{}?valueInputOption=USER_ENTERED",
                self.spreadsheet_id,
                urlencoding::encode(&range)
            ))
            .bearer_auth(token)
            .json(&json!({
                "range": range,
                "majorDimension": "ROWS",
                "values": [[formula]]
            }))
            .send()
            .map_err(|_| Error::Sheet("The sheet update did not complete.".into()))?;
        let status = response.status().as_u16();
        if status == 200 {
            self.formula_grids.remove(title);
            return Ok(());
        }
        let body = response.text().unwrap_or_default();
        Err(safe_google_error(status, &body))
    }

    fn read_row_template(&mut self, title: &str) -> Result<RowTemplate, Error> {
        let raw_range = format!("'{title}'!A2:K2");
        let range = urlencoding::encode(&raw_range);
        let raw_fields = "sheets.data.rowData.values(dataValidation,userEnteredValue,userEnteredFormat,effectiveFormat.numberFormat)";
        let fields = urlencoding::encode(raw_fields);
        let url = format!(
            "https://sheets.googleapis.com/v4/spreadsheets/{}?ranges={range}&includeGridData=true&fields={fields}",
            self.spreadsheet_id
        );
        let payload: serde_json::Value = self.get_json(&url)?;
        let cells = payload["sheets"][0]["data"][0]["rowData"][0]["values"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let cell = |index: usize| cells.get(index).cloned().unwrap_or(serde_json::Value::Null);
        let date = cell(0);
        let completed = cell(4);
        let mut template = RowTemplate {
            dates_are_serials: is_date_cell(&date) && is_date_cell(&completed),
            status_options: self.dropdown_options(&cell(2))?,
            associate_options: self.dropdown_options(&cell(3))?,
            platform_options: self.dropdown_options(&cell(6))?,
            task_type_options: self.dropdown_options(&cell(8))?,
        };
        template.platform_options = merge_known_choices(
            template.platform_options,
            &Platform::all().map(|item| item.as_str()),
        );
        template.task_type_options = merge_known_choices(
            template.task_type_options,
            &TaskType::all().map(|item| item.as_str()),
        );
        Ok(template)
    }

    /// Row 2 is the pattern. An emptied tab borrows date format and dropdowns
    /// from another associate tab that still has them, without copying that tab's values.
    fn ensure_pattern(&mut self, title: &str) -> Result<(), Error> {
        if template_ready(&self.read_row_template(title)?) {
            return Ok(());
        }
        let Some(donor) = self.pattern_tab(title)? else {
            return Ok(());
        };
        self.copy_pattern(&donor, title)
    }

    fn pattern_tab(&mut self, except: &str) -> Result<Option<String>, Error> {
        let titles = self.tab_titles()?;
        for title in titles {
            if title == except || !is_associate_month_tab(&title) {
                continue;
            }
            let Ok(template) = self.read_row_template(&title) else {
                continue;
            };
            if template_ready(&template) {
                return Ok(Some(title));
            }
        }
        Ok(None)
    }

    fn copy_pattern(&mut self, from: &str, to: &str) -> Result<(), Error> {
        let source_id = self.sheet_id(from)?;
        let destination_id = self.sheet_id(to)?;
        let mut requests = Vec::new();
        for paste_type in ["PASTE_FORMAT", "PASTE_DATA_VALIDATION"] {
            requests.push(json!({
                "copyPaste": {
                    "source": {
                        "sheetId": source_id,
                        "startRowIndex": 1,
                        "endRowIndex": 2,
                        "startColumnIndex": 0,
                        "endColumnIndex": 11
                    },
                    "destination": {
                        "sheetId": destination_id,
                        "startRowIndex": 1,
                        "endRowIndex": 2,
                        "startColumnIndex": 0,
                        "endColumnIndex": 11
                    },
                    "pasteType": paste_type,
                    "pasteOrientation": "NORMAL"
                }
            }));
        }
        self.templates.remove(to);
        self.batch(json!({ "requests": requests }))
    }

    fn batch_entry_ids(&mut self, titles: &[String]) -> Result<Vec<(String, Vec<String>)>, Error> {
        if titles.is_empty() {
            return Ok(Vec::new());
        }
        let mut url = format!(
            "https://sheets.googleapis.com/v4/spreadsheets/{}/values:batchGet?majorDimension=ROWS",
            self.spreadsheet_id
        );
        for title in titles {
            let raw = quoted(&format!("{title}!L:L"));
            let range = urlencoding::encode(&raw);
            url.push_str("&ranges=");
            url.push_str(&range);
        }
        #[derive(Deserialize)]
        struct ValueRange {
            #[serde(default)]
            values: Vec<Vec<serde_json::Value>>,
        }
        #[derive(Deserialize)]
        struct Batch {
            #[serde(default, rename = "valueRanges")]
            value_ranges: Vec<ValueRange>,
        }
        let parsed: Batch = self.get_json(&url)?;
        if parsed.value_ranges.len() != titles.len() {
            return Err(Error::Sheet(
                "The sheet did not return every Entry ID column.".into(),
            ));
        }
        let mut columns = Vec::with_capacity(titles.len());
        for (title, range) in titles.iter().zip(parsed.value_ranges) {
            let ids = range
                .values
                .into_iter()
                .map(|row| row.first().map(json_cell).unwrap_or_default())
                .collect::<Vec<_>>();
            self.entry_ids.insert(title.clone(), ids.clone());
            columns.push((title.clone(), ids));
        }
        Ok(columns)
    }
}

impl SheetPort for GoogleSheet {
    fn tab_titles(&mut self) -> Result<Vec<String>, Error> {
        self.load_tabs()?;
        Ok(self
            .tabs
            .as_ref()
            .map(|tabs| tabs.iter().map(|tab| tab.title.clone()).collect())
            .unwrap_or_default())
    }

    fn read_entry_id_columns(&mut self, titles: &[String]) -> Result<Vec<(String, Vec<String>)>, Error> {
        let mut ready = Vec::new();
        let mut missing = Vec::new();
        for title in titles {
            if let Some(ids) = self.entry_ids.get(title) {
                ready.push((title.clone(), ids.clone()));
            } else if let Some(grid) = self.grids.get(title) {
                let ids = grid
                    .iter()
                    .map(|row| row.get(11).cloned().unwrap_or_default())
                    .collect::<Vec<_>>();
                self.entry_ids.insert(title.clone(), ids.clone());
                ready.push((title.clone(), ids));
            } else {
                missing.push(title.clone());
            }
        }
        for chunk in missing.chunks(20) {
            ready.extend(self.batch_entry_ids(chunk)?);
        }
        Ok(ready)
    }

    fn read_grid(&mut self, title: &str) -> Result<Vec<Vec<String>>, Error> {
        if let Some(grid) = self.grids.get(title) {
            return Ok(grid.clone());
        }
        let grid = self.values(&format!("{title}!A:L"))?;
        self.entry_ids.insert(
            title.to_string(),
            grid.iter()
                .map(|row| row.get(11).cloned().unwrap_or_default())
                .collect(),
        );
        self.grids.insert(title.to_string(), grid.clone());
        Ok(grid)
    }

    fn insert_row(
        &mut self,
        title: &str,
        index: usize,
        values: [SheetCell; 12],
    ) -> Result<(), Error> {
        let sheet_id = self.sheet_id(title)?;
        let start = i64::try_from(index).map_err(|_| Error::InvalidSheetRow)?;
        self.forget_rows(title);
        self.batch(json!({ "requests": insert_requests(sheet_id, start) }))?;
        let row_number = start + 1;
        self.write_user_entered(title, row_number, &values)
    }

    fn row_template(&mut self, title: &str) -> Result<RowTemplate, Error> {
        self.ensure_pattern(title)?;
        self.read_row_template(title)
    }

    fn repair_totals(&mut self, title: &str, written_row: i64) -> Result<(), Error> {
        let grid = self.formulas(title)?;
        let Some(footer) = find_footer_row(&grid) else {
            return Ok(());
        };
        let footer_index = usize::try_from(footer - 1).map_err(|_| Error::InvalidSheetRow)?;
        let sum = grid
            .get(footer_index)
            .and_then(|row| row.get(MINS_COLUMN_INDEX))
            .map(String::as_str)
            .unwrap_or("");
        if sum.contains("#REF!") || !sum_covers(sum, written_row) {
            let end = footer - 1;
            if end >= 2 {
                self.write_formula(title, footer, &format!("=SUM(H2:H{end})"))?;
            }
        }
        let hour_index = footer_index + 1;
        let Some(hour_row) = grid.get(hour_index) else {
            return Ok(());
        };
        if !hour_row.iter().any(|cell| cell.contains("Total Hr =")) {
            return Ok(());
        }
        let hour = hour_row
            .get(MINS_COLUMN_INDEX)
            .map(String::as_str)
            .unwrap_or("");
        let expected = format!("=H{footer}/60");
        if hour.contains("#REF!") || !hour.replace(' ', "").eq_ignore_ascii_case(&expected) {
            self.write_formula(title, footer + 1, &expected)?;
        }
        Ok(())
    }

    fn delete_row(&mut self, title: &str, index: usize) -> Result<(), Error> {
        let sheet_id = self.sheet_id(title)?;
        let start = i64::try_from(index).map_err(|_| Error::InvalidSheetRow)?;
        self.forget_rows(title);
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

    fn write_row(
        &mut self,
        title: &str,
        index: usize,
        values: [SheetCell; 12],
    ) -> Result<(), Error> {
        let start = i64::try_from(index).map_err(|_| Error::InvalidSheetRow)?;
        self.forget_rows(title);
        self.write_user_entered(title, start + 1, &values)
    }

    fn hide_entry_id_column(&mut self, title: &str) -> Result<(), Error> {
        if self.layout_ready.contains(title) {
            return Ok(());
        }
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
        }))?;
        self.layout_ready.insert(title.to_string());
        Ok(())
    }

    fn ensure_entry_id_header(&mut self, title: &str) -> Result<(), Error> {
        if self.layout_ready.contains(title) {
            return Ok(());
        }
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
        for title in titles
            .into_iter()
            .filter(|title| is_associate_month_tab(title))
        {
            for row in self.values(&format!("{title}!D:D"))? {
                if let Some(name) = row.into_iter().next() {
                    names.push(name);
                }
            }
        }
        Ok(names)
    }

    fn duplicate_month_tab(&mut self, source_title: &str, new_title: &str) -> Result<(), Error> {
        self.duplicate_month_tab_at(source_title, new_title, None)
    }

    fn duplicate_month_tab_at(
        &mut self,
        source_title: &str,
        new_title: &str,
        index: Option<usize>,
    ) -> Result<(), Error> {
        let titles = self.tab_titles()?;
        if titles.iter().any(|title| title == new_title) {
            return Ok(());
        }
        let source_id = self.sheet_id(source_title)?;
        if let Err(error) = self.batch(duplicate_sheet_body(source_id, new_title, index)) {
            self.tabs = None;
            if already_exists(&error) {
                return Ok(());
            }
            let titles = self.tab_titles()?;
            if titles.iter().any(|title| title == new_title) {
                return Ok(());
            }
            return Err(error);
        }
        self.tabs = None;
        self.forget_rows(new_title);
        self.clear_copied_rows(new_title)
    }

    fn collapse_duplicate_entry_ids(&mut self, _title: &str) -> Result<(), Error> {
        // Duplicate Entry IDs are left in place. Deleting them removed task rows
        // and the dropdown template that holds Trafficking and QA.
        Ok(())
    }
}

fn merge_known_choices(mut options: Vec<String>, known: &[&str]) -> Vec<String> {
    for name in known {
        let present = options
            .iter()
            .any(|option| option.trim().eq_ignore_ascii_case(name));
        if !present {
            options.push((*name).to_string());
        }
    }
    options
}

/// Rows to delete so each Entry ID remains once. The newest copy stays.
/// Higher indexes are first, so deleting them does not shift the rows still to remove.
#[cfg(test)]
fn extra_entry_id_rows(ids: &[String]) -> Vec<usize> {
    let mut newest = HashMap::new();
    let mut extras = Vec::new();
    for (index, id) in ids.iter().enumerate() {
        let id = id.trim();
        if id.is_empty() || id == ENTRY_ID_HEADER {
            continue;
        }
        if let Some(previous) = newest.insert(id.to_string(), index) {
            extras.push(previous);
        }
    }
    extras.sort_unstable_by(|left, right| right.cmp(left));
    extras
}

fn duplicate_sheet_body(
    source_sheet_id: i64,
    new_title: &str,
    index: Option<usize>,
) -> serde_json::Value {
    let mut request = serde_json::json!({
        "sourceSheetId": source_sheet_id,
        "newSheetName": new_title
    });
    if let Some(index) = index {
        request["insertSheetIndex"] = serde_json::json!(index);
    }
    json!({
        "requests": [{
            "duplicateSheet": request
        }]
    })
}

fn already_exists(error: &Error) -> bool {
    error.to_string().to_ascii_lowercase().contains("already exists")
}

fn insert_requests(sheet_id: i64, start: i64) -> Vec<serde_json::Value> {
    let mut requests = vec![json!({
        "insertDimension": {
            "range": {
                "sheetId": sheet_id,
                "dimension": "ROWS",
                "startIndex": start,
                "endIndex": start + 1
            },
            "inheritFromBefore": false
        }
    })];
    // Row 2 is the hand-entered template. Copy its format and dropdowns onto the new row.
    if start > 1 {
        for paste_type in ["PASTE_FORMAT", "PASTE_DATA_VALIDATION"] {
            requests.push(json!({
                "copyPaste": {
                    "source": {
                        "sheetId": sheet_id,
                        "startRowIndex": 1,
                        "endRowIndex": 2,
                        "startColumnIndex": 0,
                        "endColumnIndex": 11
                    },
                    "destination": {
                        "sheetId": sheet_id,
                        "startRowIndex": start,
                        "endRowIndex": start + 1,
                        "startColumnIndex": 0,
                        "endColumnIndex": 11
                    },
                    "pasteType": paste_type,
                    "pasteOrientation": "NORMAL"
                }
            }));
        }
    }
    requests
}

fn is_date_cell(cell: &serde_json::Value) -> bool {
    cell["userEnteredFormat"]["numberFormat"]["type"].as_str() == Some("DATE")
        || cell["effectiveFormat"]["numberFormat"]["type"].as_str() == Some("DATE")
}

fn template_ready(template: &RowTemplate) -> bool {
    template.dates_are_serials
        && !template.status_options.is_empty()
        && !template.associate_options.is_empty()
        && !template.platform_options.is_empty()
        && !template.task_type_options.is_empty()
}

/// True when `=SUM(H2:H6)` already includes `row`. A `#REF!` sum does not.
fn sum_covers(formula: &str, row: i64) -> bool {
    let compact = formula.replace(' ', "").to_ascii_uppercase();
    let Some(rest) = compact.strip_prefix("=SUM(H") else {
        return false;
    };
    let Some((start, end)) = rest.split_once(":H") else {
        return false;
    };
    let Ok(start) = start.parse::<i64>() else {
        return false;
    };
    let Ok(end) = end.trim_end_matches(')').parse::<i64>() else {
        return false;
    };
    start <= row && row <= end
}

fn user_entered_values(values: &[SheetCell; 12]) -> Vec<serde_json::Value> {
    values
        .iter()
        .map(|cell| match cell.number {
            Some(number) => json!(number),
            None => json!(cell.display),
        })
        .collect()
}

fn rows_from_values(values: Vec<Vec<serde_json::Value>>) -> Vec<Vec<String>> {
    values
        .into_iter()
        .map(|row| row.into_iter().map(|cell| json_cell(&cell)).collect())
        .collect()
}

fn json_cell(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Number(number) => {
            if let Some(whole) = number.as_i64() {
                whole.to_string()
            } else if let Some(whole) = number.as_u64() {
                whole.to_string()
            } else {
                number.to_string()
            }
        }
        serde_json::Value::Bool(flag) => flag.to_string(),
        serde_json::Value::Null => String::new(),
        other => other.as_str().unwrap_or("").to_string(),
    }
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
    fn an_empty_date_cell_still_counts_as_a_date_pattern() {
        let filled = serde_json::json!({
            "userEnteredValue": { "numberValue": 46296 },
            "userEnteredFormat": { "numberFormat": { "type": "DATE" } }
        });
        let empty = serde_json::json!({
            "userEnteredFormat": { "numberFormat": { "type": "DATE" } }
        });
        let text = serde_json::json!({
            "userEnteredValue": { "stringValue": "10-26-2026" }
        });
        assert!(is_date_cell(&filled));
        assert!(is_date_cell(&empty));
        assert!(!is_date_cell(&text));
    }

    #[test]
    fn a_formula_grid_keeps_numbers_and_formulas() {
        let body = r#"{"values":[["10-26-2026","Campaign","Done","Sanket","10-26-2026","", "Meta",40,"Optimization","","", "entry-1"],[null,null,null,null,null,null,null,"=SUM(H2:H6)"]]}"#;
        let parsed: serde_json::Value = serde_json::from_str(body).unwrap();
        let values = parsed["values"].as_array().cloned().unwrap();
        let rows = rows_from_values(
            values
                .into_iter()
                .map(|row| row.as_array().cloned().unwrap_or_default())
                .collect(),
        );
        assert_eq!(rows[0][7], "40");
        assert_eq!(rows[1][7], "=SUM(H2:H6)");
        assert_eq!(rows[0][0], "10-26-2026");
    }

    #[test]
    fn a_repeated_entry_id_keeps_the_newest_row() {
        let ids = vec![
            "Entry ID".into(),
            String::new(),
            "task-a".into(),
            "task-a".into(),
            "task-b".into(),
            " task-b ".into(),
        ];
        assert_eq!(extra_entry_id_rows(&ids), vec![4, 2]);
    }

    #[test]
    fn a_ref_error_does_not_cover_the_new_row() {
        assert!(sum_covers("=SUM(H2:H6)", 5));
        assert!(sum_covers("=sum( H2 : H6 )", 2));
        assert!(!sum_covers("=SUM(H3:H4)", 2));
        assert!(!sum_covers("=SUM(#REF!)", 2));
    }

    #[test]
    fn a_new_row_copies_row_2_and_writes_dates_and_mins_as_numbers() {
        let requests = insert_requests(9, 2);
        let rendered = serde_json::to_string(&requests).unwrap();
        assert!(rendered.contains("\"inheritFromBefore\":false"));
        assert_eq!(rendered.matches("insertDimension").count(), 1);
        assert!(rendered.contains("PASTE_FORMAT"));
        assert!(rendered.contains("PASTE_DATA_VALIDATION"));
        assert!(rendered.contains("\"startRowIndex\":1"));
        let cells = [
            SheetCell::number(46320, "10-25-2026"),
            SheetCell::text("subject"),
            SheetCell::text("Completed"),
            SheetCell::text("Sanket "),
            SheetCell::number(46320, "10-25-2026"),
            SheetCell::blank(),
            SheetCell::text("Facebook"),
            SheetCell::number(5, "5"),
            SheetCell::text("QA"),
            SheetCell::blank(),
            SheetCell::blank(),
            SheetCell::text("id"),
        ];
        let values = user_entered_values(&cells);
        assert_eq!(values[0], 46320);
        assert_eq!(values[3], "Sanket ");
        assert_eq!(values[5], "");
        assert_eq!(values[7], 5);
        assert_eq!(values[9], "");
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
