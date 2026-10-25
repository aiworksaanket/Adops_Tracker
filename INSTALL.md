# Install AdOps Work Tracker

This build is unsigned. Windows 10 or 11 (64-bit), or macOS 12 Monterey or later. One Mac disk image runs on Apple Silicon and Intel.

The app writes only to the test sheet until you are told to switch:

https://docs.google.com/spreadsheets/d/1aMmpasd-bkrd7Clrtd5hHcbTkIqnOcDj1QY_N0p5PTI/edit?usp=sharing

The service account key is not inside the installer. You paste it once after install. It stays in the macOS Keychain or in a Windows DPAPI file for your user. It is not written into the app.

## Mac

1. Open `AdOps Work Tracker_0.1.0_universal.dmg`.
2. Drag **AdOps Work Tracker** to Applications.
3. Eject the disk image.
4. In Applications, Control-click **AdOps Work Tracker** and choose **Open**.
5. If macOS says it cannot verify the developer, choose **Open**. On newer macOS, if that choice is missing: open **System Settings → Privacy & Security**, find the blocked-app note, choose **Open Anyway**, then **Open**.
6. When Settings opens, fill in all four fields:
   - Associate name
   - Service account email
   - The test sheet link above
   - The service account key JSON, pasted once
7. Save the name and save the connection. The key field clears after it is stored. Settings should then say the key is saved.
8. In Google Sheets, share the test sheet with the service account email as **Editor**.
9. Allow the shortcut: **System Settings → Privacy & Security → Accessibility**, and turn on **AdOps Work Tracker**. Quit the app from the menu bar and open it again if the shortcut stays unavailable.
10. Copy a subject line, press Shift+Z, fill in the task, and save. The panel closes. The entry stays queued until the sheet accepts it.

Closing the panel does not delete a saved entry.

## Windows

Use `AdOps Work Tracker_0.1.0_x64-setup.exe` from the GitHub Actions artifact named `windows-installers`. The `.msi` in that same artifact is the other installer. Either one is unsigned.

1. Download the installer.
2. Start it. If SmartScreen says **Windows protected your PC**, choose **More info**, then **Run anyway**.
3. Finish the install. It installs for the current user and does not need an administrator password. If WebView2 is missing, the installer downloads it, so the machine needs a network connection that one time.
4. Open **AdOps Work Tracker** from the Start menu. Settings opens.
5. Fill in the associate name, the service account email, the test sheet link, and paste the key once. Save both parts.
6. Share the test sheet with the service account email as **Editor**.
7. Copy a subject line and press Shift+Z.

## After setup

The menu-bar icon opens the panel, History, the end-of-day summary, and Settings. Shift+Z opens the panel from the clipboard. The end-of-day summary can be copied. The app does not send email.

Quit from the menu bar. Closing the window only hides it.

## Signing later

These builds stay unsigned until you decide to pay for signing. Prices move, so treat the figures as the usual public range.

Apple: the Developer Program is $99 USD per year. That membership is what issues a Developer ID Application certificate. The disk image then has to be notarized with Apple's notary tool. A free Apple ID cannot do that. The Enterprise program is $299 per year and is not required for this app.

Windows: an organization-validated Authenticode certificate is commonly about $130 to $530 per year. Since June 2023 the private key has to sit on a hardware token or a cloud HSM, and a token is often a few hundred dollars on top. The certificate replaces "Unknown publisher" with your name. SmartScreen's reputation check is separate and does not clear on the first signed install.

Neither certificate, token, nor Apple notarization key goes in this repo or in the GitHub workflow.
