# Windows test checklist

Run this on a Windows 10 or Windows 11 64-bit PC that has never had AdOps Work Tracker installed. Use the unsigned installer from the `windows-installer` GitHub Actions run. Do not put the service account key in the repo, the workflow, or the installer.

The only sheet this build writes to is:

https://docs.google.com/spreadsheets/d/1aMmpasd-bkrd7Clrtd5hHcbTkIqnOcDj1QY_N0p5PTI/edit?usp=sharing

## Install

- [ ] SmartScreen shows the unsigned warning. **More info → Run anyway** opens the installer.
- [ ] Install finishes for the current user without an administrator password.
- [ ] The first launch opens Settings, not the quick-entry panel.
- [ ] Settings already shows the service account email and the test sheet link. It asks for the associate name and the key paste.

## Save one entry

- [ ] The test sheet is shared with the service account email as Editor.
- [ ] The name, email, test sheet link, and key are saved. The key box is empty afterward and Settings says the key is saved.
- [ ] Copy one subject line, press Shift+Z, and the panel opens with that subject.
- [ ] Choose a platform, a task type, and minutes, then save.
- [ ] The panel closes. Reopen it and the entry shows Queued, then Synced after the sheet accepts it.
- [ ] On the test sheet, the row is on that associate's month tab (`Sanket - Oct`, or `Sanket - Nov 2026` for a new month) and matches the hand-entered row's dropdown chips, date format, and alignment. The task time is a number in the Mins column. Date and Completed Date are real dates shown as MM-DD-YYYY. Column L has the Entry ID and is hidden. The row is not on another associate's tab. A normal save does not type Total Min or Total Hr.

## DPAPI key survives a restart

- [ ] Quit from the menu bar. Do not leave the app running.
- [ ] Open the app again.
- [ ] Settings does not ask for the key again. It says the key is saved.
- [ ] The key file is `%APPDATA%\AdOpsTracker\service-account-key.dpapi`. Opening that file in Notepad does not show the JSON key or a private key.

## Another Windows user cannot read the key

- [ ] Copy `service-account-key.dpapi` to a USB drive or a shared folder. Do not copy `tracker.db` if you want the second account to start clean.
- [ ] Sign in as a different Windows user on the same PC.
- [ ] Install or open the app there. It asks for setup, because that user has no key.
- [ ] Quit the app. Create `%APPDATA%\AdOpsTracker` if needed and put the copied `service-account-key.dpapi` in it.
- [ ] Open the app again. It must not treat that file as a saved key. Settings asks for the key again, or it says the saved key cannot be decrypted.
- [ ] Sign back in as the first user and confirm that user's app still says the key is saved.

## Shift+Z and the test sheet

- [ ] From the first user, Shift+Z still opens the panel while another app is in front.
- [ ] A new save lands as one new row on the test sheet, above the footer, and a second save does not duplicate the first Entry ID.
