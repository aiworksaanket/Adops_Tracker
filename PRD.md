# Product Requirements Document

## AdOps Work Tracker (Windows & Mac)

Version: 2.5  
Date: 2026-10-26  
Status: In implementation  
Platform: Windows and macOS, one codebase  
Primary users: AdOps and campaign operations team members  
Primary objective: Make daily work logging fast, reliable, and automatic, while generating a professional End-of-Day (EOD) email from the work recorded.

This file is the source of truth. If something here does not cover a case, stop and ask. Do not guess.

The core flow is: copy subject lines, press Shift+Z, review the prepared tasks, save, generate the EOD email.

## Locked decisions

These replace the earlier open items they name.

| # | Decision |
| --- | --- |
| D1 | Associate month tab. Write only to the tab for the associate saved in Settings and the work day's month. Himanshu's app never writes Himanshu's rows onto Sanket's tab. The 6:00 AM local cutoff decides the work day. Match the tab by ignoring case and extra spaces, then write to the title exactly as the sheet names it. Two forms count: `Sanket - Oct` and `Sanket - Nov 2026`. A year-less title is the 2026 tab for that month, so October 2027 does not reuse `Sanket - Oct`. A tab that only contains the month, such as `Tier - 1 (Oct 2026)`, is not a match. When this user's tab for the work month is missing, create it by duplicating this user's previous month tab, then clear the copied task rows. Keep the header, column widths, formatting, dropdowns, hidden Entry ID column, two blank rows, and the existing Total Min / Total Hr footer. Reset the SUM to those two blank rows. If that copy fails, leave the entry queued and name the tab that could not be created. Never delete or rename an existing tab. Each install creates only its own associate's tab. |
| D2 | Entry ID. Store it in the first empty column after Notes, column L, and hide that column. Do not move or insert anything into the existing 11 columns. |
| D3 | Dates. Write Date and Completed Date as MM-DD-YYYY, matching the live tracker. |
| D4 | Completed Date. When a row is created, set Completed Date to the same value as Date. Never leave it blank. Date is not an editable field. If a stored work date is ever changed, update Completed Date to that same value in the same sheet write. |
| D5 | Shortcut. The global shortcut stays Shift+Z, including while a capital Z is typed. |
| D6 | Associate name. It is not on the quick-entry panel. Settings, opened from the menu-bar icon, has the field. On first run, if no name is saved, open Settings and ask for it before the first save. Every new entry uses the saved name. Store the name in SQLite, not in the Keychain. |
| D7 | Associate whitespace. Trim spaces when the name is saved and when it is written to the sheet. Duplicate checks and daily totals compare trimmed names without case, so `Sanket ` and `Sanket` are the same person. |
| D8 | History. The menu-bar icon opens History beside Settings. It lists this app's entries grouped by work day, newest day first, and in save order within the day. Each entry shows Queued, Synced, or Needs review. Editable fields are Subject Line, Platform, Task Type, Minutes, Notes, and Date. A picked date is the work date; Completed Date is set to the same value. The 6:00 AM cutoff applies to new entries, not to a date chosen in History. |
| D9 | End-of-day email. Generate it from the menu-bar icon and from History for the current work day, using the 6:00 AM cutoff. Do not send it. Platform headings use the stored Platform value. QA, Trafficking, and Preview Link QA keep their fixed headings. Every other task type goes in one Additional Tasks section, one line per task, with no further categories. |
| D10 | Installers. Windows 10 and 11, 64-bit. macOS 12 Monterey or later, Apple Silicon and Intel. Builds are unsigned. The Mac disk image is built on a Mac. The Windows NSIS installer and MSI are built by GitHub Actions on `windows-latest`. No signing certificate and no service account key are in the workflow or the installer. The test sheet link and the service account email are built in as editable defaults. A clean launch opens Settings until the associate name and the key are saved. |
| Earlier | The app shell is Tauri, with Rust application logic in one codebase. The work day changes at 6:00 AM local time. Each task's time is written in the Mins column. Total Min and Total Hr are not columns. New sheet rows are inserted after the last non-empty row and above a `Total Min =` footer label, when that label exists. A sheet without that label still receives the row. Development writes use the test sheet only, until an explicit switch to the live tracker. |

Test sheet, and the only sheet the app may write to until told otherwise:

https://docs.google.com/spreadsheets/d/1aMmpasd-bkrd7Clrtd5hHcbTkIqnOcDj1QY_N0p5PTI/edit?usp=sharing

The service account key, tokens, and other secrets are never placed in source, git, logs, error text, or the installer.

## 1. Product overview

AdOps Work Tracker is a lightweight desktop application that records daily work without the user manually editing Google Sheets.

It runs in the background and opens a floating panel when the user presses Shift+Z.

Copied campaign subject lines from Excel, Google Sheets, or another application fill the form. One usable line opens one task. Multiple lines open one editable task section per line.

A save writes the tasks to local SQLite first. The panel closes after that local save. Google Sheets is updated in the background.

### 1.1 Goals

- Reduce the time required to log daily AdOps activities.
- Eliminate repetitive typing of campaign names.
- Support one task or many tasks in one save.
- Calculate daily minutes against a nine-hour target, warn from seven hours, and block saves that would add minutes past nine hours.
- Preserve the existing Google Sheets tracker.
- Generate a consistent EOD email.
- Work on Windows and macOS from one codebase.
- Keep entries when the network is unavailable.

### 1.2 Out of scope for V1

- Automatic measurement of time spent in other applications.
- Automatic time tracking from keyboard or mouse activity.
- Automatic task duration from elapsed clock time.
- Sending the EOD email.
- User-configurable EOD heading templates.
- A web administration dashboard.
- Advanced reporting beyond the daily total and the History view.
- Separate headings or categories inside Additional Tasks.
- Creating a month tab for a different associate.
- A login or sign-up flow.
- Packing the service account key into the app.

History and editing past entries are in scope. They are not "advanced reporting".

## 2. Workflow

1. The user copies one or more campaign subject lines.
2. The user presses Shift+Z anywhere in Windows or macOS.
3. The panel opens from the right edge and reads the clipboard.
4. One subject line opens the compact form. Multiple lines open one card per line. No usable text opens a blank form.
5. The user reviews the subject lines and completes the required fields.
6. The app validates the entries.
7. The app calculates the projected daily total and warns from 420 minutes or blocks above 540 minutes.
8. The user saves. The local SQLite write is the save. The panel then closes.
9. The sheet write runs in the background.
10. At the end of the day, the user generates and copies the EOD email. The app does not send it.

Closing the panel does not discard entries already in the local queue.

## 3. Architecture

- Tauri for the shell, window, global shortcut, and clipboard read.
- Rust (`tracker-core`) for validation, the work date, SQLite, the queue, and credential storage.
- OS-specific modules behind one interface:
  - Windows: UI Automation where a foreground integration is required, and DPAPI current-user for the key.
  - macOS: Accessibility APIs where a foreground integration is required, and the login Keychain for the key.
- SQLite for preferences, every saved task, and retry state.
- Google Sheets API for reading, appending, and updating tracker rows.

Clipboard text is read through the system clipboard when Shift+Z is pressed. The app does not continuously monitor the clipboard and does not clear or overwrite it.

The packaged app is a Windows installer and a macOS `.app` / `.dmg`. Neither package contains credentials.

Shift+Z and both single-line and multi-line clipboard reads must be tested on Windows and macOS.

### 3.1 Panel

- Register Shift+Z globally.
- Open from the right edge.
- Read the clipboard only when that shortcut opens the panel.
- If the panel is already open, focus it and do not replace what the user is editing.
- Escape, or the close control, hides the panel without saving the form.
- After a successful local save, play a short success state for 600–900 ms, then hide the panel. Reduced motion shortens this.
- If validation fails, or the daily limit blocks the save, the panel stays open and keeps the entered data.
- A Sheets or network failure does not keep the panel open. The entry is already Queued.
- If the local save fails, the panel stays open and keeps the entered data.

### 3.2 Visual design

The panel is a minimal productivity tool with a refined blue accent, consistent spacing, rounded fields and cards, subtle shadows, and restrained transparency. Single-task mode stays compact. Multi-task mode expands. Controls have hover, focus, pressed, disabled, and loading states. Text contrast stays readable. Keyboard navigation works.

### 3.3 Motion

| Interaction | Duration |
| --- | --- |
| Panel opens | 180–220 ms |
| Panel closes | 150–180 ms |
| Multi-task expansion | 200–280 ms |
| Add or remove task | 120–180 ms |
| Dropdown transitions | 100–150 ms |
| Success feedback | 600–900 ms before closing |

These are targets, not extra delays before validation or saving. Honor reduced motion: Windows "Animation effects", and macOS "Reduce motion".

## 4. Clipboard

Ignore empty lines. Trim surrounding whitespace on each line and preserve the rest of the campaign name, including interior spaces. CRLF, LF, and CR produce the same lines. Never merge distinct lines.

If a line contains tabs, keep that whole line as one subject. Do not turn each cell into a task. The user can edit it before saving.

A leading BOM is ignored. The clipboard contents stay on the clipboard.

## 5. Task form

| Field | Required | Behavior |
| --- | --- | --- |
| Subject Line | Yes | Filled from the clipboard when available; editable |
| Platform | Yes | Dropdown |
| Minutes | Yes | Whole number the user enters |
| Task Type | Yes | Dropdown |
| Notes | No | Optional |
| Date | Automatic | Work date from the 6:00 AM rule. Not shown as an editable field |
| Associate | Configured once | Stored in settings and copied onto each task |
| Status | Automatic | Completed |

Each task has its own Platform, Minutes, Task Type, and Notes. Date, associate, and status are applied to every saved task.

### 5.1 Platform

Facebook, CM360, DV360, GoogleAds, Multiplatform, None, Spreadsheet, Excel, YouTube, Website.

### 5.2 Task type

Client Call, Trafficking, QA, Pulled Preview Links, Preview Link QA, Floodlight, Training, Reporting, Operations, Optimization.

These lists are fixed until a configuration feature is explicitly requested.

### 5.3 Work date and associate

The work day is the computer's local calendar date. Before 6:00 AM local time, the work day is the previous calendar date. From 6:00 AM onward, it is that calendar date. The user cannot type a date during task entry.

The associate name is not shown on the quick-entry panel. Settings stores it. A blank or whitespace-only name is missing. On first run, Settings opens before the first save. New entries copy the saved name.

Saving a name trims spaces, then checks it against the Associate dropdown on the sheet. The saved spelling is the dropdown option, including a trailing space when the option has one. The name is saved only when a tab for that person exists for the current work month, or for the previous month so the next tab can be copied. Example: `Himanshu` matches the dropdown and the tab `Himanshu - Oct`. A name that is not in the dropdown, or that has no such tab, is not saved.

- A match saves the sheet's spelling. Prefer an exact trimmed spelling when one exists; otherwise use the most common spelling among the matches. Show `Matched existing associate: <name>` with that spelling.
- No match shows `This name is not in the sheet yet`. The user can confirm that trimmed name or go back and fix it. Nothing is saved until they confirm.
- If the sheet is not connected, or the associate column cannot be read, say so. The user can save the trimmed name locally or cancel. Do not pretend it matched.

Changing the saved name counts local entries whose trimmed associate matches the old name, ignoring case. When that count is greater than zero, ask `Update all N entries to the new name?` with Update and Cancel. Cancel keeps the old name and does not change entries. Update changes those SQLite rows, including queued rows, immediately. Synced rows are queued through the edit path: re-read the row, confirm its Entry ID matches, and only then write the new name. Skip a row that fails that check, mark it Needs review, and say which entry was skipped. Only rows whose Entry ID belongs to this app are touched.

The work date stored at save time stays on that entry, including while it is queued.

### 5.4 Minutes

Minutes are a positive whole number. Zero, negative, blank, and non-numeric values are invalid. Do not split time across tasks and do not assume tasks took the same amount of time.

### 5.5 Multi-task

Each non-empty line is its own card. The user can edit each card, remove a card, and add another task. Show the combined minutes. Save all tasks with one button. If any task is invalid, save none of the batch. If only one task remains, return to the compact form.

## 6. Validation

Run validation when the user saves, not on every keystroke. On failure, highlight the invalid fields, show a short field-specific message, keep the form, and focus the first invalid field. Notes may be blank.

In a batch, name the specific task and field. Do not save a partial batch.

Separate from required-field checks:

- Similar-work warning, which still allows Save Anyway. The exact similarity rule is not decided; do not invent one.
- Daily limit, below.
- Google Sheets connection or save error. This does not block the user. The entry stays Queued.
- Missing associate configuration.
- Missing month tab, once sync runs. The entry stays Queued.

## 7. Daily total

The target is 9 × 60 = 540 minutes. The warning starts at 7 × 60 = 420 minutes.

Daily Total is the sum of Minutes for the current associate and work date, counting each local entry once, whether Queued or Synced. Needs review entries count once too.

Projected Total for a new save is Daily Total plus the minutes in the panel. For an edit, it is Daily Total minus the old minutes plus the new minutes.

| Projected total | Behavior |
| --- | --- |
| 0–419 min | No limit warning |
| 420–540 min | Warning. Show the current total, new minutes, projected total, and remaining minutes to 540. The user may cancel or save |
| More than 540 min, and this save adds minutes | Blocked. Show the current total, new minutes, projected total, and overage. Save is disabled. There is no Save Anyway |
| Already over 540, and this save does not add minutes | The indicator shows the day is over the limit. The save is allowed so the user can correct an entry |

The same check applies to a whole batch and to a Minutes edit. Duplicate warnings, when they exist, still have Save Anyway. The daily limit does not.

The panel shows the logged total, remaining time to nine hours, pending minutes when the form has them, and the warning or blocked state.

## 8. Entry ID and duplicates

Each task has one stable Entry ID. Retries reuse it. Before appending, the app looks for that Entry ID in the sheet so a timeout after a successful append cannot create a second row.

The Entry ID is written in column L, the first column after Notes, with header `Entry ID`. That column is hidden. Columns A–K stay as they are.

Column order:

| Column | Header | App writes |
| --- | --- | --- |
| A | Date | Work date, MM-DD-YYYY |
| B | Subject Line | Yes |
| C | Status | Completed |
| D | Associate | Saved name, trimmed |
| E | Completed Date | Same MM-DD-YYYY value as Date, never blank |
| F | Number of Ads/LI/AdGroups/Placements | Blank |
| G | Platform | Yes |
| H | Mins | That task's time, as a number |
| I | Task Type | Yes |
| J | Format | Blank |
| K | Notes | Yes, or blank |
| L | Entry ID | Hidden helper |

There is no Total Min column and no Total Hr column. Column H, headed `Mins`, is the only place a task's time is stored. A save writes that number into the new row's Mins cell. An edit of that task updates the same cell. `Total Min =` and `Total Hr =` are labels on a footer row, usually in column F, with formulas in the Mins column that add those task times. A normal save never types those labels and never shows an alert when they are missing. Creating next month's tab is the exception: the duplicated footer stays, and the app resets the SUM and the hour formula so they cover the two blank rows.

Row 2 of a month tab is the hand-entered pattern. A new row copies that row's formatting and dropdown validation, then the values are written with `USER_ENTERED`. Date and Completed Date use the same storage as row 2: a real date serial with number format `mm-dd-yyyy` when row 2 is a date, or plain text when row 2 is text. Mins is a number. Number of Ads and Format stay blank. Status, Associate, Platform, and Task Type are written as the exact dropdown option. Matching ignores case and surrounding spaces, then keeps the sheet's spelling, including a trailing space. A value that is not in that column's list is not written. The entry is marked Needs review and the alert names the value. The Platform, Task Type, and associate lists in the app come from those dropdowns and are read again when Settings saves the connection or the key.

Similar-work detection compares subject line, associate, platform, task type, work date, and notes, with minutes as a supporting signal. A match warns and offers Cancel or Save Anyway. It does not reject the save. Matching subject lines alone are not proof of a duplicate. The exact match rule is still open.

## 9. Google Sheets

Append to the user's own sheet. Do not replace existing rows. Until an explicit instruction, use only the test sheet in the locked-decisions section.

### 9.1 Month tab

Select this associate's worksheet for the work day's month, using D1. Example: Sanket on 19 October 2026 uses `Sanket - Oct`. A 1:00 AM entry on 1 November 2026 still uses October. Sanket on 2 November 2026 uses `Sanket - Nov 2026`, created by copying `Sanket - Oct` when that November tab is not there yet. Duplicate checks look only at this associate's tabs. A missing previous month leaves the entry Queued and names the tab that was not created. The app does not write to another associate's tab and does not delete or rename any tab.

A History date change that belongs on another month tab moves the row. The old row stays until the destination tab exists. The move re-reads the old row and continues only when its Entry ID matches and the pre-edit Subject Line, Platform, Task Type, and Minutes still match. It then deletes that row and inserts the entry above the destination footer. If the new write does not finish, the entry stays queued and the next attempt inserts it on the destination tab. A failed check deletes nothing and marks the entry Needs review.

### 9.2 Footer

The data tab may have blank rows and a footer row. That footer is the row that contains the label `Total Min =`. The label is not a column, and neither is `Total Hr =`. Insert the new row after the last non-empty row above that label, so the task stays above the blank padding and the footer, inside the Mins sum. The task's own time goes in its Mins cell. If the label is missing, append the row after the last non-empty row. That does not show an alert and does not leave the entry queued. The app never writes `Total Min` or `Total Hr`. Never append below a footer that is already on the sheet. After a confirmed write, store that sheet row number on the local entry.

### 9.3 Offline queue

Every task and every history edit is written to SQLite before any network call. The local write is the save.

Sheet writes are a background job. They never block the panel, History, or the EOD generator.

A failed write waits 30 seconds, then 2 minutes, then 10 minutes, then every 10 minutes with no end. Queued entries are never dropped, expired, or deleted because sync failed. They survive restarts and reboots.

Each entry shows Queued or Synced. A refused edit shows Needs review.

Flush the queue in original save order. Do not send an edit before that entry's original write. An edit to a row that has never been written updates the queued record, so the first write carries the edited values.

A Sheets error uses the existing connection warning. It does not block the user.

If the service account email, sheet link, or key is missing, local save still works and sync does not start. Show a configuration warning before sync. Setup tells the user to share the sheet with the service account email as Editor. A permission error points back to that step.

### 9.4 Editing a sheet row

Editable fields are Subject Line, Platform, Task Type, Minutes, Notes, and Date. Subject Line, Platform, Task Type, and Minutes use the same validation as a new entry. Notes may be blank. Date is a real calendar date written as MM-DD-YYYY. Completed Date is written as that same date. Status, Associate, and the columns the app leaves blank stay as they are. Once the similarity rule exists, these edits use it too.

The 7-hour warning and 9-hour block apply when the edit changes minutes on a work day. That includes a date change, which adds the entry's minutes to the destination day. An edit that keeps both the date and the minutes does not raise the limit. There is no Save Anyway for the limit.

Before updating a row that is already on the sheet, re-read it and confirm both:

- the row's Entry ID matches the local Entry ID, and
- the row's current Subject Line, Platform, Task Type, and Minutes match the local pre-edit values.

If both match, write that row, including Notes, Date, and Completed Date, then mark the edit Synced. A date on a different month tab follows the move in section 9.1 instead of writing the old row in place.

If they do not match, do not write to that row. Reconcile only when exactly one sheet row has that Entry ID and its values match the pre-edit record. Store that row number and apply the edit. Otherwise refuse, mark the entry Needs review, keep the local edit, and show a warning that names the entry.

A row that has not reached the sheet keeps the edited values on its queued create. The first write uses the edited date and that date's month tab.

## 10. EOD email

Generate the email from local SQLite so it works offline. History edits are included. Do not send the email.

Subject: `Agency_EOD_Summary_MM.DD.YYYY`, using the work date. Example for 19 October 2026: `Agency_EOD_Summary_10.19.2026`.

Body starts with:

```
Hi Team,

Please find today’s updates below:
```

Fixed headings, only when that task type has rows, grouped also by Platform:

- QA: `Performed QA for the below Campaigns on [Platform]:`
- Trafficking: `Trafficked Below Campaigns on [Platform]:`
- Preview Link QA: `Performed Preview links QA for the below Campaigns on [Platform]:`

`[Platform]` is the saved Platform value, copied exactly. Facebook stays Facebook. A note of "Meta" does not change the heading. Whether a heading should ever say Meta is still open, so the app does not build that.

Headings appear in this order, and only when that task type has rows: QA, then Trafficking, then Preview Link QA. Within a task type, one heading per Platform, in the order those platforms first appear that day. Bullets under a heading stay in save order. A bullet is `- `, the full subject line, and, when Notes are present, ` - ` and the notes. Do not invent notes by splitting the campaign name. Do not drop repeated subject lines.

Every other task type goes in one `Additional Tasks:` section after the fixed headings. There are no further categories. Each task is one bullet in save order: `- Subject Line (Task Type)`. Notes use the same ` - ` suffix. A day with no rows in a section omits that section.

An entry waiting to be deleted is left out. Queued and Needs review entries are included, because the email comes from the local log and must work offline. The preview shows a notice when any included entry is Queued or Needs review. That notice is not part of the copied subject or body, and the body does not label those rows as synced.

The preview is editable. Copy subject and Copy body are separate. There is no send action.

Example for 19 October 2026. The subject is `Agency_EOD_Summary_10.19.2026`. A 1:00 AM entry on 1 November 2026 uses the previous work day, so its subject is `Agency_EOD_Summary_10.31.2026`.

```
Hi Team,

Please find today’s updates below:

Performed QA for the below Campaigns on Facebook:
- Campaign Alpha
- Campaign Beta - resized

Performed QA for the below Campaigns on DV360:
- Campaign Gamma

Trafficked Below Campaigns on Facebook:
- Campaign Delta

Additional Tasks:
- Team meeting (Operations)
- Weekly numbers (Reporting) - final
```

## 11. History

History opens from the menu-bar icon. It lists every local entry for the saved associate, grouped by work day. The newest day is first. Within a day, entries stay in save order. Queued entries are included. Each entry shows Subject Line, Platform, Task Type, Minutes, Notes, Date, and one of Queued, Synced, or Needs review. A confirmed delete that is still waiting on the sheet shows Deleting. Each day shows its total against 540 minutes.

An edit is written to SQLite before any network call. The sheet update then follows section 9.4 and does not block the screen.

Delete asks `Delete this entry?` with Delete and Cancel. Cancel changes nothing. Only an entry stored by this app can be deleted. History never lists or deletes someone else's row. An entry that is not on the sheet is removed locally. An entry that is on the sheet stays in History until the sync job re-reads that row, confirms the Entry ID, and deletes the sheet row. If that check fails, the sheet row stays, the local entry stays, and it is marked Needs review.

Needs review has a Retry action. Retry queues the entry for the same row check. It does not skip the check. If the check fails again, the entry returns to Needs review.

## 12. Authentication

There is no login or sign-up. Settings, opened from the menu-bar icon, holds the associate name, the service account email, the Google Sheet link, and the one-time key paste. The test sheet link and `searchtest@searchtest-511520.iam.gserviceaccount.com` are the defaults. Both can be edited. Any Google account works. Do not require `@gmail.com`. The associate name is a normal SQLite setting. The key is the only value that goes into the Keychain or DPAPI. The key is never bundled in the app, the installer, or the repo.

The key JSON is requested once, encrypted, and not requested again unless it is missing or cannot be decrypted.

On a clean machine, the first launch opens Settings and keeps opening it until the associate name and the key are saved. The email and the test sheet link are already filled in. After those are saved, the app stays hidden until Shift+Z or the menu bar. Until an explicit switch, the sheet link must be the test sheet.

- Windows: DPAPI current-user (`CryptProtectData` without the local-machine flag). The blob is stored under `%APPDATA%\AdOpsTracker\`.
- macOS: the user's login Keychain, as an item owned by the app.

The key is decrypted in memory only. It is never written to disk unencrypted, logged, shown in an error, or put in a crash report. SQLite stores the email and the sheet link, not the key.

## 13. Local database

SQLite is the source for History, the daily total, and the EOD. It stores every saved task, the entry ID, save order, save time, work date, sheet row number, status, next retry time, retry count, the pre-edit values of a queued edit, and whether a delete is waiting on the sheet. It survives restarts.

Opening the panel, saving, History, editing, and EOD generation work offline.

## 14. Acceptance criteria

### Clipboard and panel

- One copied subject line and Shift+Z open a filled single-task form.
- Several subject lines open one card each.
- Blank lines are ignored and campaign names are preserved.
- Each task can be edited or removed.
- The panel opens from the right, expands for several tasks, and closes smoothly.
- This is verified on Windows and macOS.
- Reduced motion is respected on each OS.

### Validation and daily total

- Missing Subject Line, Platform, Minutes, or Task Type prevents saving, and those fields are highlighted.
- Notes may be blank. Invalid minutes are rejected.
- A batch names the invalid tasks and does not save part of the batch.
- Below 420 minutes, no limit warning.
- From 420 through 540, a warning appears and saving is allowed.
- Above 540, a save that adds minutes is blocked, the overage is shown, and there is no Save Anyway.
- Editing Minutes uses the same check.
- Retries do not count an entry twice.
- Totals use the associate and the work date.

### Sync

- With the network off, a save writes to SQLite, the panel closes, and the entry shows Queued. The UI does not wait on the network.
- Retries follow 30 seconds, 2 minutes, and 10 minutes, then every 10 minutes. The entry survives a restart.
- On reconnect, rows reach the sheet in save order, with no duplicate Entry IDs, and then show Synced.
- New rows land after the last data row and above a `Total Min =` footer label when the sheet already has one. A sheet without that label still receives the row. The app does not write `Total Min` or `Total Hr`, and it does not show an alert about them. Each task's time is in the Mins column, and an edit updates that cell.
- A new row copies row 2's formatting and dropdowns. Dates match row 2's type. Mins is a number. Dropdown values use the sheet's exact spelling. A value missing from the dropdown is not written and the entry shows Needs review, naming that value.
- Platform, Task Type, and the associate check use the sheet dropdowns, read again when Settings connects.
- Rows go to this associate's month tab from D1. A tab that cannot be created leaves the entry Queued and names that tab. Another associate's tab is never written.
- Date and Completed Date are MM-DD-YYYY and equal.
- The Entry ID is in hidden column L and the original 11 columns are intact.

### History edits

- History groups this app's entries by work day, newest day first, with Queued, Synced, or Needs review on each entry and the day's total against 540 minutes.
- Subject Line, Platform, Task Type, Minutes, Notes, and Date can be edited. The edit is stored locally before the sheet is touched.
- A date change writes the same Completed Date. A change of month moves the row onto that month's tab after the Entry ID check. A missing destination tab leaves the old row in place and keeps the entry queued.
- The 7-hour warning and 9-hour block apply to an edit that changes minutes, including a move onto another day. An edit that keeps the date and the minutes does not raise the limit.
- A synced edit updates only the verified row.
- A mismatch does not write. The app reconciles only a single matching Entry ID row, or marks Needs review.
- An offline edit syncs after the original write.
- Delete asks for confirmation, removes only this app's entry, and deletes the sheet row only after the Entry ID check passes.
- Retry runs the same check again for a Needs review entry.

### Auth and EOD

- No login screen. Setup is the service account email, the sheet link, and the key JSON once.
- Restarting does not ask for the key again.
- The Windows blob cannot be decrypted by a different Windows user on that PC.
- The macOS key is in the Keychain, not a plain file.
- The key is absent from the installer, logs, errors, and git.
- If the sheet is not shared with the service account as Editor, the message points to that step.
- The EOD subject, introduction, fixed headings, platform grouping, Additional Tasks lines, notes, preview, and separate copy actions match section 10. The email is not sent.
- A Queued or Needs review entry is included from the local log, and the preview says it is not on the sheet yet.

## 15. Still open

Do not decide these in code.

- The exact similar-work comparison.
- Whether an EOD heading should ever use a Notes value such as "Meta" instead of the Platform value.
- A master sheet for team review.

## 16. Build phases

Phase A. Tauri window, Shift+Z, live clipboard read, and local save through the existing core.

Phase B. Google Sheets sync using the decisions in this file, including the footer insert, Entry ID idempotency, and the row check before an edit. Show Queued and Synced. A live test-sheet write and Shift+Z on this build are still to be confirmed.

Phase C. History for every saved work day, with edits, confirmed delete, and manual retry going through the Phase B row check, and the daily limit on minute changes.

Phase D. EOD preview and copy for the current work day, using section 10. Do not send.

Phase E. Unsigned Mac `.dmg` and Windows installers, per D10, plus install steps and a Windows DPAPI checklist.

Stop after each phase for review.
