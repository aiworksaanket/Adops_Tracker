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
6. When Settings opens, the service account email and the test sheet link are already filled in. You can change them. Enter:
   - Associate name (it must match a dropdown name that already has a tab, such as `Himanshu - Oct`)
   - The service account key JSON, pasted once
7. Save the name. The key field clears after it is stored. Settings should then say the key is saved.
8. In Google Sheets, share the test sheet with the service account email as **Editor**.
9. Allow the shortcut: **System Settings → Privacy & Security → Accessibility**, and turn on **AdOps Work Tracker**. Quit the app from the menu bar and open it again if the shortcut stays unavailable.
10. Copy a subject line, press Shift+Z, fill in the task, and save. The panel closes. The entry stays queued until the sheet accepts it.

Closing the panel does not delete a saved entry.

## Windows

Teammates install the per-user setup program. It does not need an administrator password. The `.msi` from the private `windows-installers` artifact is the alternative installer. Both are unsigned. The public download below is the setup `.exe` only. It is not live until that download location is approved.

Paste this into PowerShell. It downloads the latest setup program, installs it for the current user, and opens the app:

```powershell
$exe = Join-Path $env:TEMP "AdOpsWorkTracker-setup.exe"
Invoke-WebRequest -Uri "https://github.com/aiworksaanket/adops-tracker-install/releases/latest/download/AdOpsWorkTracker-setup.exe" -OutFile $exe -UseBasicParsing
Start-Process -FilePath $exe -ArgumentList "/S" -Wait
Start-Process "$env:LOCALAPPDATA\AdOps Work Tracker\adops-tracker.exe"
```

If SmartScreen says **Windows protected your PC**, choose **More info**, then **Run anyway**. If WebView2 is missing, the installer downloads it, so the machine needs a network connection that one time.

Settings opens on the first launch. The service account email and the test sheet link are already filled in. Enter the associate name and paste the key once. Share the test sheet with the service account email as **Editor**. Copy a subject line and press Shift+Z.

## After setup

The menu-bar icon opens the panel, History, the end-of-day summary, and Settings. Shift+Z opens the panel from the clipboard. The end-of-day summary can be copied. The app does not send email.

Quit from the menu bar. Closing the window only hides it.

## Signing later

These builds stay unsigned until you decide to pay for signing. Prices move, so treat the figures as the usual public range.

Apple: the Developer Program is $99 USD per year. That membership is what issues a Developer ID Application certificate. The disk image then has to be notarized with Apple's notary tool. A free Apple ID cannot do that. The Enterprise program is $299 per year and is not required for this app.

Windows: an organization-validated Authenticode certificate is commonly about $130 to $530 per year. Since June 2023 the private key has to sit on a hardware token or a cloud HSM, and a token is often a few hundred dollars on top. The certificate replaces "Unknown publisher" with your name. SmartScreen's reputation check is separate and does not clear on the first signed install.

Neither certificate, token, nor Apple notarization key goes in this repo or in the GitHub workflow.
