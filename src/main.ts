import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { currentMonitor, getCurrentWindow, LogicalSize } from "@tauri-apps/api/window";
import appIconUrl from "../src-tauri/icons/128x128.png";
import {
  armWater,
  type CueStore,
  clampHours,
  cueToOpen,
  dueReminders,
  formatDeviceTime,
  reminderKey,
  waterKey,
  formatIstStamp,
  istDateKey,
  istParts,
  istWallToInstant,
  type Reminder,
  readCueStore,
  reminderInstant,
  SNOOZE_MINUTES,
  waterIsDue,
} from "./cues";
import { attachProof } from "./proof/field";
import "./styles.css";

interface LogEntry {
  entry_id: string;
  subject_line: string;
  minutes: number;
  sync_status: string;
  eod_only: boolean;
}

interface Session {
  associate: string | null;
  work_date: string;
  total_minutes: number;
  remaining_minutes: number;
  overage_minutes: number;
  band: "normal" | "approaching" | "exceeded";
  warning_minutes: number;
  target_minutes: number;
  platforms: string[];
  task_types: string[];
  entries: LogEntry[];
  notice: string | null;
  email: string | null;
  sheet_link: string | null;
  key_saved: boolean;
  share_instructions: string;
}

interface HistoryEntry {
  entry_id: string;
  subject_line: string;
  platform: string;
  task_type: string;
  minutes: number;
  notes: string;
  work_date: string;
  sync_status: string;
  pending_delete: boolean;
  eod_only: boolean;
}

interface HistoryPayload {
  work_date: string;
  total_minutes: number;
  entries: HistoryEntry[];
}

type DeleteResult =
  | { kind: "removed" }
  | { kind: "queued" }
  | { kind: "failed"; message: string };

type AssociateSave =
  | { kind: "saved"; name: string; message: string }
  | { kind: "not_in_sheet"; name: string }
  | { kind: "not_checked"; name: string; message: string }
  | { kind: "confirm_rename"; name: string; count: number; message: string }
  | { kind: "invalid"; message: string };

type SharedField = "platform" | "minutes" | "taskType" | "notes";

interface Draft {
  ignored: Set<string>;
  subject: string;
  platform: string;
  minutes: string;
  taskType: string;
  notes: string;
  eodOnly: boolean;
  /** True when ATAT last wrote this field and the user has not edited it since. */
  atatOwned: Record<SharedField, boolean>;
}

interface FieldError {
  task_index: number;
  field: "subject_line" | "platform" | "minutes" | "task_type";
  message: string;
}

interface LimitInfo {
  current_total: number;
  new_minutes: number;
  projected_total: number;
  remaining_minutes: number;
  overage_minutes: number;
  headline: string | null;
}

type SaveResult =
  | { kind: "saved"; pending?: boolean }
  | { kind: "needs_confirmation"; limit: LimitInfo }
  | { kind: "blocked"; limit: LimitInfo }
  | { kind: "invalid"; errors: FieldError[] }
  | { kind: "missing_associate"; message: string }
  | { kind: "failed"; message: string };

const reduceMotion = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
const root = document.querySelector<HTMLDivElement>("#app");
if (!root) {
  throw new Error("Missing app root");
}

let session: Session | null = null;
let connectionDirty = false;
let drafts: Draft[] = [blankDraft()];
let atatOn = false;
let applyingAtat = false;
let pendingFocus: number | null = null;
let errors: FieldError[] = [];
let banner: { tone: "warn" | "block" | "error" | "note"; title: string; body: string } | null = null;
let saving = false;
const CUE_KEY = "adops-cues-v1";
let cues: CueStore = loadCues();
let activeCue: { kind: "reminder"; reminder: Reminder } | { kind: "water" } | null = null;
let cueRevealed = false;
let hiddenByUser = false;
let parkedCueKeys = new Set<string>();
let shortcutNote = "";
let importNote = "";
let historyEntries: HistoryEntry[] = [];
let historyTotal = 0;
let historyDate = "";
let currentView: "entry" | "reminders" | "history" | "settings" | "eod" = "entry";
let editingId = "";
let confirmingDeleteId = "";
let historyNote = "";
const historyErrors = new Map<string, string>();

type ThemeChoice = "system" | "light" | "dark";
const THEME_KEY = "adops-theme";
const themeQuery = window.matchMedia("(prefers-color-scheme: dark)");

function storedTheme(): ThemeChoice {
  const value = localStorage.getItem(THEME_KEY);
  return value === "light" || value === "dark" ? value : "system";
}

function applyTheme(choice: ThemeChoice): void {
  const dark = choice === "dark" || (choice === "system" && themeQuery.matches);
  document.documentElement.dataset.theme = dark ? "dark" : "light";
  localStorage.setItem(THEME_KEY, choice);
}

themeQuery.addEventListener("change", () => {
  if (storedTheme() === "system") {
    applyTheme("system");
  }
});

applyTheme(storedTheme());

root.innerHTML = `
  <section class="panel is-entry" id="panel">
    <header data-tauri-drag-region="deep">
      <button class="header-tool back-button" id="back" type="button" aria-label="Back" title="Back" data-tauri-drag-region="false">
        <svg viewBox="0 0 24 24" width="16" height="16" aria-hidden="true"><path d="M15 6l-6 6 6 6" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>
      </button>
      <div class="brand">
        <img class="app-icon" src="${appIconUrl}" alt="" width="28" height="28" />
        <h1 id="panel-title"><span id="panel-title-text">Work Log</span><span class="app-version">${__APP_VERSION__}</span></h1>
      </div>
      <div class="date-pill" id="work-date" data-tauri-drag-region="false" aria-label="Work day">
        <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true"><rect x="2.25" y="3.25" width="11.5" height="10.5" rx="1.5" fill="none" stroke="currentColor" stroke-width="1.4"/><path d="M2.25 6.5h11.5M5 2v2.5M11 2v2.5" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/></svg>
        <span id="work-date-label"></span>
      </div>
      <div class="header-tools">
        <button class="header-tool" id="show-summary" type="button" aria-label="Summary" title="Summary (Shift + S)" data-tauri-drag-region="false">
          <svg viewBox="0 0 24 24" width="16" height="16" aria-hidden="true"><path d="M7 3.5h6.2L18 8.2V19a1.5 1.5 0 0 1-1.5 1.5h-9A1.5 1.5 0 0 1 6 19V5A1.5 1.5 0 0 1 7.5 3.5H7z" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/><path d="M13 3.8V8h4.2" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/><path d="M8.5 12.2h5.2M8.5 15.4h3.2" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/><path d="M17.6 2.2l.45 1.25 1.25.45-1.25.45-.45 1.25-.45-1.25-1.25-.45 1.25-.45.45-1.25z" fill="currentColor"/></svg>
        </button>
        <button class="header-tool" id="show-history" type="button" aria-label="History" title="History" data-tauri-drag-region="false">
          <svg viewBox="0 0 24 24" width="16" height="16" aria-hidden="true"><path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/><path d="M3 3v5h5" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/><path d="M12 7v5l4 2" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>
        </button>
        <button class="header-tool" id="show-settings" type="button" aria-label="Settings" title="Settings" data-tauri-drag-region="false">
          <svg viewBox="0 0 24 24" width="16" height="16" aria-hidden="true"><path d="M12 15.5a3.5 3.5 0 1 0 0-7 3.5 3.5 0 0 0 0 7z" fill="none" stroke="currentColor" stroke-width="1.6"/><path d="M19.4 13.1a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V19a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H4a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H10a1.7 1.7 0 0 0 1-1.5V4a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V10c.3.7.9 1.2 1.6 1.3H20a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1.1z" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/></svg>
        </button>
      </div>
      <div class="window-buttons">
        <button class="icon-button" id="minimize" type="button" aria-label="Minimize" data-tauri-drag-region="false">
          <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true"><path d="M3.5 8h9" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/></svg>
        </button>
        <button class="icon-button" id="close" type="button" aria-label="Close" data-tauri-drag-region="false">
          <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true"><path d="M4.5 4.5l7 7M11.5 4.5l-7 7" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/></svg>
        </button>
      </div>
    </header>
    <nav class="view-tabs" id="view-tabs" aria-label="Work Log sections">
      <button class="view-tab is-selected" id="tab-log" type="button" role="tab" aria-selected="true">
        <svg viewBox="0 0 16 16" width="15" height="15" aria-hidden="true"><path d="M3.2 2.2h6.2L12.8 5.6V13.2a.8.8 0 0 1-.8.8H3.2a.8.8 0 0 1-.8-.8V3a.8.8 0 0 1 .8-.8z" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"/><path d="M9.2 2.4V5.4h3" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"/><path d="M4.6 8h4.2M4.6 10.4h2.6" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/></svg>
        Work Log
      </button>
      <button class="view-tab" id="tab-reminders" type="button" role="tab" aria-selected="false">
        <svg viewBox="0 0 16 16" width="15" height="15" aria-hidden="true"><path d="M8 2.2a1.1 1.1 0 0 0-1.1 1.1v.5C4.6 4.3 3.4 6 3.4 8.2v2.1l-.8 1.1h10.8l-.8-1.1V8.2c0-2.2-1.2-3.9-3.5-4.4v-.5A1.1 1.1 0 0 0 8 2.2z" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"/><path d="M6.6 11.8a1.4 1.4 0 0 0 2.8 0" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/></svg>
        Reminders
      </button>
    </nav>
    <div class="stage" id="stage">
    <div class="summary" id="summary"></div>
    <div class="notice" id="notice"></div>
    <div class="today" id="today"></div>
    <div class="tasks" id="tasks"></div>
    <section class="reminders" id="reminders">
      <h2>Add Reminder</h2>
      <label class="field"><span>Subject</span>
        <input id="reminder-line" maxlength="160" placeholder="Enter reminder subject..." spellcheck="true" />
      </label>
      <div class="when">
        <div class="when-caption">
          <span>Date &amp; Time</span>
          <span>India Standard Time</span>
        </div>
        <div class="when-grid">
          <input id="reminder-date" type="date" aria-label="Date in India Standard Time" />
          <input id="reminder-time" type="time" aria-label="Time in India Standard Time" />
        </div>
        <p class="when-note" id="reminder-local"></p>
      </div>
      <p class="error" id="reminder-message" hidden></p>
      <div id="reminder-list"></div>
      <div class="reminder-footer">
        <p class="reminder-count" id="reminder-count">
          <svg viewBox="0 0 16 16" width="15" height="15" aria-hidden="true"><path d="M3 4.5h10M3 8h10M3 11.5h10" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/></svg>
          <span id="reminder-count-label">My Reminders (0)</span>
        </p>
        <button class="primary" id="add-reminder" type="button">Save Reminder</button>
      </div>
    </section>
    <div class="success" id="success" aria-live="polite">Saved</div>
    <div class="actions" id="actions"></div>
      <section class="settings" id="settings">
      <div class="settings-scroll">
      <p id="setup-note" hidden></p>
      <section class="settings-group" aria-labelledby="settings-associate">
        <h2 id="settings-associate">Associate</h2>
        <label class="field"><span>Associate name</span>
          <input id="associate-name" autocomplete="name" spellcheck="false" />
        </label>
        <p class="error" id="associate-message" hidden></p>
        <div class="row-actions" id="associate-actions"></div>
      </section>
      <section class="settings-group" aria-labelledby="settings-sheet">
        <h2 id="settings-sheet">Google Sheet</h2>
        <label class="field"><span>Service account email</span>
          <input id="account-email" autocomplete="off" spellcheck="false" />
        </label>
        <label class="field"><span>Google Sheet link</span>
          <input id="sheet-link" autocomplete="off" spellcheck="false" />
        </label>
        <div class="key-row">
          <p id="key-status"></p>
          <button class="secondary" id="replace-key" type="button">Replace key</button>
        </div>
        <label class="field" id="key-field" hidden><span>New service account key</span>
          <textarea id="account-key" spellcheck="false" autocomplete="off" placeholder="Paste a new JSON key. The saved key is never shown."></textarea>
        </label>
      </section>
      <section class="settings-group" aria-labelledby="settings-water">
        <h2 id="settings-water">Water break</h2>
        <p class="settings-note">A water break stays on screen until you choose OK. The next one is counted from that OK.</p>
        <label class="check-row">
          <input id="water-enabled" type="checkbox" />
          <span>Remind me to drink water</span>
        </label>
        <div class="hours-row">
          <span>Every</span>
          <input id="water-hours" type="number" min="1" max="8" step="1" value="2" inputmode="numeric" aria-label="Hours between water breaks" />
          <span>hours</span>
        </div>
        <p class="settings-note" id="water-next"></p>
      </section>
      <section class="settings-group" aria-labelledby="settings-windows">
        <h2 id="settings-windows">Windows</h2>
        <label class="check-row">
          <input id="launch-at-login" type="checkbox" />
          <span>Open when I sign in to Windows</span>
        </label>
        <p class="settings-note" id="launch-note">Opening the app again shows the copy already running, including an older version, so the sheet is updated once.</p>
      </section>
      <fieldset class="theme-choice">
        <legend>Theme</legend>
        <label><input type="radio" name="theme" value="system" /> System</label>
        <label><input type="radio" name="theme" value="light" /> Light</label>
        <label><input type="radio" name="theme" value="dark" /> Dark</label>
      </fieldset>
      <p id="share-note"></p>
      </div>
      <div class="settings-footer">
        <p id="settings-status" hidden></p>
        <button class="primary" id="save-connection" type="button">Save</button>
      </div>
    </section>
    <section class="history" id="history"></section>
    <section class="eod" id="eod">
      <p id="eod-date"></p>
      <p class="warn" id="eod-notice" hidden></p>
      <label class="field"><span>Subject</span>
        <textarea id="eod-subject" rows="2" spellcheck="false"></textarea>
      </label>
      <label class="field"><span>Body</span>
        <textarea id="eod-body" rows="16" spellcheck="true"></textarea>
      </label>
      <p id="eod-status"></p>
      <div class="row-actions">
        <button class="secondary" id="copy-subject" type="button">Copy subject</button>
        <button class="primary" id="copy-body" type="button">Copy body</button>
      </div>
    </section>
    </div>
    <div class="cue" id="cue" hidden>
      <div class="cue-card" id="cue-card" role="alertdialog" aria-modal="true" aria-labelledby="cue-title">
        <div class="cue-main">
          <div class="cue-art" id="cue-art"></div>
          <div class="cue-copy">
            <h2 id="cue-title"></h2>
            <p class="cue-line" id="cue-line"></p>
            <p id="cue-detail"></p>
          </div>
        </div>
        <div class="cue-actions">
          <button class="primary" id="cue-ok" type="button">OK</button>
          <button class="secondary cue-again" id="cue-again" type="button" hidden>Remind Me Again</button>
        </div>
      </div>
    </div>
  </section>
`;

const panel = required<HTMLElement>("#panel");
const panelTitle = required<HTMLElement>("#panel-title-text");
const workDate = required<HTMLElement>("#work-date");
const workDateLabel = required<HTMLElement>("#work-date-label");
const summary = required<HTMLElement>("#summary");
const today = required<HTMLElement>("#today");
const associateName = required<HTMLInputElement>("#associate-name");
const associateMessage = required<HTMLElement>("#associate-message");
const associateActions = required<HTMLElement>("#associate-actions");
const accountEmail = required<HTMLInputElement>("#account-email");
const sheetLink = required<HTMLInputElement>("#sheet-link");
const accountKey = required<HTMLTextAreaElement>("#account-key");
const keyStatus = required<HTMLElement>("#key-status");
const keyField = required<HTMLElement>("#key-field");
const replaceKey = required<HTMLButtonElement>("#replace-key");
const settingsStatus = required<HTMLElement>("#settings-status");
const shareNote = required<HTMLElement>("#share-note");
const summaryButton = required<HTMLButtonElement>("#show-summary");
const historyButton = required<HTMLButtonElement>("#show-history");
const settingsButton = required<HTMLButtonElement>("#show-settings");
const notice = required<HTMLElement>("#notice");
const setupNote = required<HTMLElement>("#setup-note");
const history = required<HTMLElement>("#history");
const eodDate = required<HTMLElement>("#eod-date");
const eodNotice = required<HTMLElement>("#eod-notice");
const eodSubject = required<HTMLTextAreaElement>("#eod-subject");
const eodBody = required<HTMLTextAreaElement>("#eod-body");
const eodStatus = required<HTMLElement>("#eod-status");
const tasks = required<HTMLElement>("#tasks");
const actions = required<HTMLElement>("#actions");

required<HTMLButtonElement>("#back").addEventListener("click", () => {
  showEntry();
  paint();
});
summaryButton.addEventListener("click", () => {
  void openEod();
});
historyButton.addEventListener("click", () => {
  void openHistory();
});
settingsButton.addEventListener("click", () => {
  void openSettings();
});
replaceKey.addEventListener("click", () => {
  keyField.hidden = false;
  accountKey.value = "";
  accountKey.focus();
});
document.querySelectorAll<HTMLInputElement>('input[name="theme"]').forEach((input) => {
  input.addEventListener("change", () => {
    if (input.checked && (input.value === "system" || input.value === "light" || input.value === "dark")) {
      applyTheme(input.value);
    }
  });
});
document.querySelector("header")?.addEventListener("pointerdown", () => {
  finishWindowSize();
});
window.addEventListener("keydown", (event) => {
  if (event.repeat || event.isComposing) {
    return;
  }
  if (event.key !== "s" && event.key !== "S") {
    return;
  }
  if (!event.shiftKey || event.altKey || event.ctrlKey || event.metaKey) {
    return;
  }
  const target = event.target;
  if (
    target instanceof HTMLElement &&
    target.closest("input, textarea, select, [contenteditable='true']")
  ) {
    return;
  }
  event.preventDefault();
  void openEod();
});
for (const id of ["#minimize", "#close"]) {
  const button = required<HTMLButtonElement>(id);
  button.addEventListener("mousedown", (event) => {
    event.stopPropagation();
    if (event.button !== 0) {
      return;
    }
    event.preventDefault();
    void closePanel();
  });
  button.addEventListener("click", () => {
    void closePanel();
  });
}

document.addEventListener("keydown", (event) => {
  if (event.key === "Escape") {
    event.preventDefault();
    void closePanel();
  }
});

required<HTMLButtonElement>("#save-connection").addEventListener("click", () => {
  void saveSettings();
});
for (const id of ["#associate-name", "#account-email", "#sheet-link"]) {
  required<HTMLInputElement>(id).addEventListener("input", () => {
    connectionDirty = true;
  });
}
required<HTMLInputElement>("#launch-at-login").addEventListener("change", () => {
  const input = required<HTMLInputElement>("#launch-at-login");
  const note = required<HTMLElement>("#launch-note");
  const enabled = input.checked;
  void invoke("set_launch_at_login", { enabled })
    .then(() => {
      note.textContent =
        "Opening the app again shows the copy already running, including an older version, so the sheet is updated once.";
    })
    .catch((error: unknown) => {
      input.checked = !enabled;
      note.textContent =
        typeof error === "string"
          ? error
          : error instanceof Error
            ? error.message
            : "Windows sign-in could not be updated.";
    });
});
required<HTMLButtonElement>("#copy-subject").addEventListener("click", () => {
  void copyEod("subject");
});
required<HTMLButtonElement>("#copy-body").addEventListener("click", () => {
  void copyEod("body");
});

bindCues();
void boot();

async function boot(): Promise<void> {
  await listen("cue-tick", () => {
    tickCues();
  });
  await listen<string>("shortcut-unavailable", () => {
    shortcutNote =
      "Shift+Z is unavailable. Use the menu bar icon. On macOS, allow AdOps Work Tracker in Accessibility settings.";
    paintChrome();
  });
  await listen<{ subjects: string[]; note?: string | null }>("panel-open", (event) => {
    noteShownByUser();
    showEntry();
    void refreshAndOpen(event.payload.subjects, event.payload.note ?? "");
  });
  await listen("show-settings", () => {
    noteShownByUser();
    void openSettings();
  });
  await listen("show-history", () => {
    noteShownByUser();
    void openHistory();
  });
  await listen("show-eod", () => {
    noteShownByUser();
    void openEod();
  });
  await listen("show-entry", () => {
    noteShownByUser();
    showEntry();
    paint();
  });
  await listen("focus-minutes", () => {
    noteShownByUser();
    showEntry();
    paint();
    focusMinutes();
  });
  await listen("sync-updated", () => {
    void refreshSession();
    if (panel.classList.contains("is-history")) {
      void loadHistory();
    }
  });
  try {
    session = await invoke<Session>("session");
  } catch (error) {
    banner = {
      tone: "error",
      title: "Could not open the local log",
      body: error instanceof Error ? error.message : "The local database could not be read.",
    };
  }
  paint();
  if (setupIncomplete(session)) {
    await openSettings();
  }
}

async function refreshAndOpen(subjects: string[], note: string): Promise<void> {
  let sessionError = "";
  try {
    session = await invoke<Session>("session");
  } catch (error) {
    sessionError = error instanceof Error ? error.message : "The local database could not be read.";
  }
  applySubjects(subjects, note);
  if (sessionError) {
    banner = { tone: "error", title: "Could not open the local log", body: sessionError };
    paintChrome();
  }
}

function applySubjects(subjects: string[], note: string): void {
  if (hasUnsavedWork()) {
    paint();
    focusMinutes();
    return;
  }
  panel.classList.remove("is-success", "is-closing");
  errors = [];
  banner = null;
  importNote = note;
  atatOn = false;
  drafts = subjects.length === 0 ? [blankDraft()] : subjects.map((subject) => ({ ...blankDraft(), subject }));
  paint();
  focusMinutes();
}

function hasUnsavedWork(): boolean {
  if (drafts.length > 1) {
    return true;
  }
  return drafts.some(
    (draft) =>
      draft.subject.trim() !== "" ||
      draft.platform.trim() !== "" ||
      draft.minutes.trim() !== "" ||
      draft.taskType.trim() !== "" ||
      draft.notes.trim() !== "" ||
      draft.eodOnly,
  );
}

function paint(): void {
  paintChrome();
  paintTasks();
  paintActions();
  scheduleFit();
}

function paintChrome(): void {
  const label = session ? formatWorkDate(session.work_date) : "";
  workDateLabel.textContent = label;
  workDate.setAttribute("aria-label", label ? `Work day ${label}` : "Work day");
  const pending = pendingMinutes();
  const total = session?.total_minutes ?? 0;
  const projected = total + pending;
  const band = bandFor(projected);
  summary.className = `summary ${band === "normal" ? "" : band}`.trim();
  const logged = document.createElement("strong");
  logged.textContent = `${formatMinutes(total)} logged`;
  summary.replaceChildren(logged);
  const detail = document.createElement("div");
  if (band === "exceeded") {
    detail.textContent = `${formatMinutes(Math.max(projected - target(), 0))} over nine hours`;
  } else {
    detail.textContent = `${formatMinutes(Math.max(target() - projected, 0))} left before nine hours`;
  }
  summary.append(detail);
  if (pending > 0) {
    const pendingLine = document.createElement("span");
    pendingLine.className = "pending";
    pendingLine.textContent = `Pending ${formatMinutes(pending)}`;
    summary.append(pendingLine);
  }

  notice.replaceChildren();
  if (shortcutNote) {
    notice.append(bannerElement("note", "Shortcut", shortcutNote));
  }
  if (session?.notice) {
    notice.append(bannerElement("warn", "Sheet sync", session.notice));
  }
  if (banner) {
    notice.append(bannerElement(banner.tone, banner.title, banner.body));
  }
  paintToday();
}

function paintToday(): void {
  today.replaceChildren();
  const entries = session?.entries ?? [];
  if (entries.length === 0) {
    return;
  }
  const heading = document.createElement("h2");
  heading.textContent = "Today";
  today.append(heading);
  for (const entry of entries) {
    const row = document.createElement("div");
    row.className = "today-row";
    const subject = document.createElement("span");
    subject.textContent = entry.eod_only
      ? entry.subject_line
      : `${entry.subject_line} · ${formatMinutes(entry.minutes)}`;
    const status = document.createElement("span");
    status.className = `pill ${entry.eod_only ? "synced" : entry.sync_status}`;
    status.textContent = entry.eod_only ? "EOD" : statusLabel(entry.sync_status);
    row.append(subject, status);
    today.append(row);
  }
}

function setupIncomplete(current: Session | null): boolean {
  if (!current) {
    return true;
  }
  const filled = (value: string | null) => Boolean(value && value.trim());
  return (
    !filled(current.associate) ||
    !filled(current.email) ||
    !filled(current.sheet_link) ||
    !current.key_saved
  );
}

function showEntry(): void {
  panel.classList.add("is-entry");
  panel.classList.remove("is-settings", "is-history", "is-eod", "is-reminders");
  panelTitle.textContent = "Work Log";
  setHeaderMode("entry");
  setTab("log");
  revealView("entry");
}

function showReminders(): void {
  panel.classList.add("is-reminders");
  panel.classList.remove("is-entry", "is-settings", "is-history", "is-eod", "is-success", "is-closing");
  panelTitle.textContent = "Work Log";
  setHeaderMode("entry");
  setTab("reminders");
  revealView("reminders");
  seedReminderForm();
  paintReminderList();
  scheduleFit();
}

function setTab(tab: "log" | "reminders"): void {
  const log = required<HTMLButtonElement>("#tab-log");
  const reminders = required<HTMLButtonElement>("#tab-reminders");
  log.classList.toggle("is-selected", tab === "log");
  reminders.classList.toggle("is-selected", tab === "reminders");
  log.setAttribute("aria-selected", tab === "log" ? "true" : "false");
  reminders.setAttribute("aria-selected", tab === "reminders" ? "true" : "false");
}

function showConnection(current: Session | null): void {
  associateName.value = current?.associate ?? "";
  accountEmail.value = current?.email ?? "";
  sheetLink.value = current?.sheet_link ?? "";
}

function keepConnection(current: Session | null): void {
  if (!current) {
    return;
  }
  if (!associateName.value.trim() && current.associate?.trim()) {
    associateName.value = current.associate;
  }
  if (!accountEmail.value.trim() && current.email?.trim()) {
    accountEmail.value = current.email;
  }
  if (!sheetLink.value.trim() && current.sheet_link?.trim()) {
    sheetLink.value = current.sheet_link;
  }
}

async function openSettings(): Promise<void> {
  panel.classList.add("is-settings");
  panel.classList.remove("is-entry", "is-reminders", "is-history", "is-eod", "is-success", "is-closing");
  panelTitle.textContent = "Settings";
  setHeaderMode("settings");
  revealView("settings");
  connectionDirty = false;
  showConnection(session);
  accountKey.value = "";
  keyField.hidden = true;
  paintKeyStatus();
  await refreshSession();
  if (!connectionDirty) {
    showConnection(session);
  }
  paintKeyStatus();
  selectTheme(storedTheme());
  void invoke<boolean>("launch_at_login")
    .then((enabled) => {
      required<HTMLInputElement>("#launch-at-login").checked = enabled;
    })
    .catch(() => undefined);
  settingsStatus.hidden = true;
  settingsStatus.textContent = "";
  shareNote.textContent = session?.share_instructions ?? "";
  const firstRun = setupIncomplete(session);
  setupNote.hidden = !firstRun;
  setupNote.textContent = firstRun
    ? "Enter your associate name and paste the service account key once. The test sheet link and service account email are filled in. You can change them."
    : "";
  associateMessage.hidden = true;
  associateMessage.textContent = "";
  renderAssociateActions("save");
  scheduleFit();
}

function renderAssociateActions(mode: "save" | "confirm" | "rename"): void {
  associateActions.replaceChildren();
  if (mode === "save") {
    return;
  }
  if (mode === "confirm") {
    associateActions.append(
      actionButton("Confirm", "primary", () => {
        void commitAssociate(true, false);
      }),
      actionButton("Fix", "secondary", () => {
        associateMessage.hidden = true;
        renderAssociateActions("save");
        associateName.focus();
      }),
    );
    return;
  }
  associateActions.append(
    actionButton("Update", "primary", () => {
      void commitAssociate(true, true);
    }),
    actionButton("Cancel", "secondary", () => {
      associateName.value = session?.associate ?? "";
      associateMessage.hidden = true;
      renderAssociateActions("save");
    }),
  );
}

async function openEod(): Promise<void> {
  panel.classList.add("is-eod");
  panel.classList.remove("is-entry", "is-reminders", "is-settings", "is-history", "is-success", "is-closing");
  panelTitle.textContent = "Summary";
  setHeaderMode("eod");
  revealView("eod");
  eodStatus.textContent = "";
  try {
    const draft = await invoke<{
      subject: string;
      body: string;
      notice: string | null;
      work_date: string;
    }>("end_of_day");
    eodDate.textContent = `Work day ${draft.work_date}`;
    eodSubject.value = draft.subject;
    eodBody.value = draft.body;
    eodNotice.hidden = !draft.notice;
    eodNotice.textContent = draft.notice ?? "";
  } catch (error) {
    eodDate.textContent = "";
    eodSubject.value = "";
    eodBody.value = "";
    eodNotice.hidden = false;
    eodNotice.textContent = errorText(error);
  }
  scheduleFit();
}

async function copyEod(part: "subject" | "body"): Promise<void> {
  const raw = part === "subject" ? eodSubject.value : eodBody.value;
  const text = raw.replace(/\r?\n/g, "\r\n");
  try {
    await invoke("copy_text", { text });
    eodStatus.textContent = part === "subject" ? "Subject copied." : "Body copied.";
  } catch (error) {
    eodStatus.textContent = errorText(error);
  }
}

async function openHistory(): Promise<void> {
  panel.classList.add("is-history");
  panel.classList.remove("is-entry", "is-reminders", "is-settings", "is-eod", "is-success", "is-closing");
  panelTitle.textContent = "History";
  setHeaderMode("history");
  revealView("history");
  editingId = "";
  confirmingDeleteId = "";
  historyErrors.clear();
  historyNote = "";
  historyDate = "";
  await refreshSession();
  await loadHistory();
  scheduleFit();
}

async function loadHistory(): Promise<void> {
  try {
    const payload = await invoke<HistoryPayload>("history", historyDate ? { workDate: historyDate } : {});
    historyDate = payload.work_date;
    historyEntries = payload.entries;
    historyTotal = payload.total_minutes;
    historyNote = "";
  } catch (error) {
    historyEntries = [];
    historyTotal = 0;
    historyNote = errorText(error);
  }
  paintHistory();
}

function paintHistory(): void {
  history.replaceChildren();
  history.append(historyBar());
  if (historyNote) {
    const note = document.createElement("p");
    note.className = "error";
    note.textContent = historyNote;
    history.append(note);
  }
  if (banner && (banner.tone === "warn" || banner.tone === "error" || banner.tone === "block")) {
    history.append(bannerElement(banner.tone, banner.title, banner.body));
  }
  const list = document.createElement("div");
  list.className = "history-list";
  if (historyEntries.length === 0) {
    const empty = document.createElement("p");
    empty.className = "muted";
    empty.textContent = historyNote ? "" : "No entries for this day.";
    if (!historyNote) {
      list.append(empty);
    }
  } else {
    for (const entry of historyEntries) {
      list.append(historyCard(entry));
    }
  }
  history.append(list);
}

function historyBar(): HTMLElement {
  const bar = document.createElement("div");
  bar.className = "history-bar";
  const dateLabel = document.createElement("label");
  dateLabel.className = "history-date";
  dateLabel.append(miniIcon(CALENDAR_ICON));
  const value = document.createElement("span");
  value.className = "history-date-value";
  value.setAttribute("aria-hidden", "true");
  value.textContent = historyDate || "MM-DD-YYYY";
  const input = document.createElement("input");
  input.type = "date";
  input.setAttribute("aria-label", "History day");
  input.value = sheetDateToInput(historyDate);
  input.addEventListener("change", () => {
    const next = inputDateToSheet(input.value);
    if (!next || next === input.value || next === historyDate) {
      input.value = sheetDateToInput(historyDate);
      return;
    }
    historyDate = next;
    editingId = "";
    confirmingDeleteId = "";
    historyErrors.clear();
    void loadHistory().then(scheduleFit);
  });
  dateLabel.append(value, input);
  const split = document.createElement("span");
  split.className = "history-split";
  split.setAttribute("aria-hidden", "true");
  const total = document.createElement("p");
  total.className = "history-total";
  total.append(miniIcon(CLOCK_ICON), document.createTextNode(`${formatMinutes(historyTotal)} logged`));
  bar.append(dateLabel, split, total);
  return bar;
}

function historyCard(entry: HistoryEntry): HTMLElement {
  const card = document.createElement("article");
  card.className = "history-card";
  if (editingId === entry.entry_id) {
    card.classList.add("is-editing");
    card.append(historyEditor(entry));
    return card;
  }
  const top = document.createElement("div");
  top.className = "history-top";
  const subject = document.createElement("h3");
  subject.textContent = entry.subject_line;
  subject.title = entry.subject_line;
  top.append(subject, statusPill(entry));
  const meta = document.createElement("div");
  meta.className = "history-meta";
  if (!entry.eod_only) {
    meta.append(
      metaItem(platformIcon(entry.platform), entry.platform),
      metaSplit(),
      metaItem(miniIcon(TAG_ICON), entry.task_type),
      metaSplit(),
      metaItem(miniIcon(CLOCK_ICON), formatMinutes(entry.minutes)),
    );
  }
  const notes = document.createElement("div");
  notes.className = "history-notes";
  const copy = document.createElement("p");
  const noteText = entry.notes.trim();
  copy.className = noteText ? "history-note" : "history-note is-empty";
  if (noteText) {
    copy.title = noteText;
  }
  const noteCopy = document.createElement("span");
  noteCopy.className = "history-note-text";
  noteCopy.textContent = noteText || "No notes added";
  copy.append(miniIcon(NOTE_ICON), noteCopy);
  const actions = document.createElement("div");
  actions.className = "history-actions";
  if (confirmingDeleteId === entry.entry_id) {
    const question = document.createElement("span");
    question.className = "history-confirm";
    question.textContent = "Delete this entry?";
    actions.append(
      question,
      actionButton("Delete", "primary", () => {
        void confirmDelete(entry.entry_id);
      }),
      actionButton("Cancel", "secondary", () => {
        confirmingDeleteId = "";
        paintHistory();
      }),
    );
  } else if (!entry.pending_delete) {
    actions.append(
      iconAction("Edit", PENCIL_ICON, "edit", () => {
        editingId = entry.entry_id;
        confirmingDeleteId = "";
        historyErrors.clear();
        paintHistory();
      }),
      iconAction("Delete", TRASH_ICON, "delete", () => {
        confirmingDeleteId = entry.entry_id;
        paintHistory();
      }),
    );
  }
  notes.append(copy, actions);
  card.append(top, ...(entry.eod_only ? [] : [meta]), notes);
  return card;
}

function statusPill(entry: HistoryEntry): HTMLElement {
  const wrap = document.createElement("div");
  wrap.className = "history-status";
  if (entry.eod_only && entry.sync_status !== "needs_review") {
    const pill = document.createElement("span");
    pill.className = "status-pill eod";
    pill.textContent = "EOD";
    wrap.append(pill);
    return wrap;
  }
  const failed = entry.sync_status === "needs_review";
  const synced = entry.sync_status === "synced" && !entry.pending_delete;
  const pill = document.createElement("span");
  pill.className = failed ? "status-pill failed" : synced ? "status-pill synced" : "status-pill pending";
  pill.append(miniIcon(failed ? ALERT_ICON : synced ? CHECK_ICON : DOT_ICON));
  pill.append(document.createTextNode(failed ? "Failed" : synced ? "Synced" : "Pending"));
  wrap.append(pill);
  if (failed) {
    wrap.append(
      actionButton("Retry", "secondary", () => {
        void retryHistoryEntry(entry.entry_id);
      }),
    );
  }
  return wrap;
}

function metaItem(icon: SVGSVGElement, text: string): HTMLElement {
  const item = document.createElement("span");
  item.className = "history-meta-item";
  item.append(icon, document.createTextNode(text));
  return item;
}

function metaSplit(): HTMLElement {
  const split = document.createElement("span");
  split.className = "history-dot";
  split.setAttribute("aria-hidden", "true");
  return split;
}

function iconAction(label: string, path: string, tone: "edit" | "delete", onClick: () => void): HTMLButtonElement {
  const button = document.createElement("button");
  button.type = "button";
  button.className = tone === "delete" ? "history-icon danger" : "history-icon";
  button.setAttribute("aria-label", label);
  button.title = label;
  button.append(miniIcon(path));
  button.addEventListener("click", onClick);
  return button;
}

function platformIcon(platform: string): SVGSVGElement {
  const name = platform.trim().toLowerCase();
  if (name === "facebook") {
    return miniIcon(FACEBOOK_ICON);
  }
  if (name === "youtube") {
    return miniIcon(PLAY_ICON);
  }
  if (name === "website") {
    return miniIcon(GLOBE_ICON);
  }
  if (name === "excel" || name === "spreadsheet") {
    return miniIcon(GRID_ICON);
  }
  return miniIcon(LAYERS_ICON);
}

const CALENDAR_ICON = '<rect x="2.2" y="3.2" width="11.6" height="10.4" rx="1.6" fill="none" stroke="currentColor" stroke-width="1.4"/><path d="M2.2 6.4h11.6M5 2v2.4M11 2v2.4" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>';
const CLOCK_ICON = '<circle cx="8" cy="8" r="5.2" fill="none" stroke="currentColor" stroke-width="1.4"/><path d="M8 5.1V8l2 1.3" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>';
const TAG_ICON = '<path d="M2.4 8.1 7.8 2.7h5.1v5.1L7.5 13.2 2.4 8.1z" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/><circle cx="10.3" cy="5.5" r="0.8" fill="currentColor"/>';
const NOTE_ICON = '<path d="M4 2.4h5.2L12.6 5.8V13.2a.8.8 0 0 1-.8.8H4.8a.8.8 0 0 1-.8-.8V3.2a.8.8 0 0 1 .8-.8H4z" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"/><path d="M9 2.6V6h3.3M5.4 8.2h5.2M5.4 10.6h3.4" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>';
const PENCIL_ICON = '<path d="M9.2 3.1 12.6 6.5 6.2 12.9 2.6 13.2 2.9 9.6 9.2 3.1z" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/><path d="M8.2 4.1 11.6 7.5" fill="none" stroke="currentColor" stroke-width="1.4"/>';
const TRASH_ICON = '<path d="M3.4 4.6h9.2M6.2 4.6V3.2h3.6v1.4M4.6 4.6l.5 8.2h5.8l.5-8.2" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>';
const CHECK_ICON = '<circle cx="8" cy="8" r="5.2" fill="none" stroke="currentColor" stroke-width="1.4"/><path d="M5.4 8.1 7.1 9.8 10.7 6.2" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>';
const DOT_ICON = '<circle cx="8" cy="8" r="2.2" fill="currentColor"/>';
const ALERT_ICON = '<circle cx="8" cy="8" r="5.2" fill="none" stroke="currentColor" stroke-width="1.4"/><path d="M8 5.1v3.4M8 10.8h.01" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>';
const LAYERS_ICON = '<path d="M8 2.3 13.2 5 8 7.7 2.8 5 8 2.3zM3.1 7.1 8 9.6l4.9-2.5M3.1 9.6 8 12.1l4.9-2.5" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round" stroke-linecap="round"/>';
const FACEBOOK_ICON = '<path d="M9.2 13.6V8.8h1.6l.2-1.7H9.2V6c0-.5.1-.8.8-.8h1V3.6c-.3 0-1-.1-1.7-.1-1.5 0-2.5.9-2.5 2.5v1.1H5.2v1.7h1.6v4.8h2.4z" fill="currentColor"/>';
const PLAY_ICON = '<circle cx="8" cy="8" r="5.2" fill="none" stroke="currentColor" stroke-width="1.3"/><path d="M7 5.8v4.4l3.6-2.2L7 5.8z" fill="currentColor"/>';
const GLOBE_ICON = '<circle cx="8" cy="8" r="5.2" fill="none" stroke="currentColor" stroke-width="1.3"/><path d="M3 8h10M8 2.9c1.4 1.5 2.1 3.2 2.1 5.1S9.4 11.6 8 13.1C6.6 11.6 5.9 9.9 5.9 8S6.6 4.4 8 2.9z" fill="none" stroke="currentColor" stroke-width="1.2"/>';
const GRID_ICON = '<rect x="3" y="3" width="10" height="10" rx="1.4" fill="none" stroke="currentColor" stroke-width="1.3"/><path d="M3 6.5h10M3 9.5h10M6.5 3v10M9.5 3v10" fill="none" stroke="currentColor" stroke-width="1.1"/>';

function miniIcon(body: string): SVGSVGElement {
  return svg(body);
}

function historyEditor(entry: HistoryEntry): HTMLElement {
  const form = document.createElement("div");
  form.className = "editor";
  form.dataset.eodOnly = entry.eod_only ? "true" : "false";
  form.append(
    eodToggle(entry.eod_only, (checked) => {
      form.dataset.eodOnly = checked ? "true" : "false";
      form.querySelectorAll<HTMLElement>("[data-eod-detail]").forEach((field) => {
        field.hidden = checked;
      });
    }),
    labeledField("Subject line", "subject_line", "text", entry.subject_line, historyIgnore(entry.entry_id, "subject")),

    eodDetail(labeledSelect("Platform", "platform", choiceList(session?.platforms, PLATFORM_OPTIONS), entry.platform), entry.eod_only),
    eodDetail(labeledSelect("Task type", "task_type", choiceList(session?.task_types, TASK_TYPE_OPTIONS), entry.task_type), entry.eod_only),
    eodDetail(labeledField("Minutes", "minutes", "text", entry.minutes > 0 ? String(entry.minutes) : ""), entry.eod_only),
    labeledField("Notes", "notes", "text", entry.notes, historyIgnore(entry.entry_id, "notes")),
    labeledField("Date", "work_date", "date", sheetDateToInput(entry.work_date)),
  );
  const row = document.createElement("div");
  row.className = "row-actions";
  row.append(
    actionButton("Save", "primary", () => {
      void saveHistoryEdit(entry.entry_id, form, false);
    }),
    actionButton("Cancel", "secondary", () => {
      editingId = "";
      historyErrors.clear();
      banner = null;
      paintHistory();
      paintChrome();
    }),
  );
  form.append(row);
  return form;
}

const historyIgnores = new Map<string, Set<string>>();

function historyIgnore(entryId: string, scope: string): { has(key: string): boolean; add(key: string): void } {
  const key = `${entryId}:${scope}`;
  let set = historyIgnores.get(key);
  if (!set) {
    set = new Set();
    historyIgnores.set(key, set);
  }
  return set;
}

function scopedIgnore(set: Set<string>, scope: string): { has(key: string): boolean; add(key: string): void } {
  return {
    has: (key) => set.has(`${scope}:${key}`),
    add: (key) => {
      set.add(`${scope}:${key}`);
    },
  };
}

function labeledField(
  label: string,
  field: string,
  type: string,
  value: string,
  ignored?: { has(key: string): boolean; add(key: string): void },
): HTMLLabelElement {
  const wrap = document.createElement("label");
  wrap.className = historyErrors.has(field) ? "field invalid" : "field";
  wrap.append(document.createTextNode(label));
  const input = document.createElement("input");
  input.type = type;
  input.dataset.field = field;
  input.value = value;
  wrap.append(input);
  if (ignored && (field === "subject_line" || field === "notes")) {
    attachProof(input, field === "notes" ? "notes" : "subject", ignored);
  }
  const message = historyErrors.get(field);
  if (message) {
    const error = document.createElement("p");
    error.className = "error";
    error.textContent = message;
    wrap.append(error);
  }
  return wrap;
}

function labeledSelect(label: string, field: string, options: string[], value: string): HTMLLabelElement {
  const wrap = document.createElement("label");
  wrap.className = historyErrors.has(field) ? "field invalid" : "field";
  wrap.append(document.createTextNode(label));
  const select = document.createElement("select");
  select.dataset.field = field;
  const placeholder = document.createElement("option");
  placeholder.value = "";
  placeholder.textContent = "Choose";
  select.append(placeholder);
  for (const option of options) {
    const item = document.createElement("option");
    item.value = option;
    item.textContent = option;
    select.append(item);
  }
  select.value = options.includes(value) ? value : "";
  wrap.append(select);
  const message = historyErrors.get(field);
  if (message) {
    const error = document.createElement("p");
    error.className = "error";
    error.textContent = message;
    wrap.append(error);
  }
  return wrap;
}

async function saveHistoryEdit(entryId: string, form: HTMLElement, acknowledge: boolean): Promise<void> {
  const value = (field: string) => {
    const element = form.querySelector(`[data-field="${field}"]`);
    if (element instanceof HTMLInputElement || element instanceof HTMLSelectElement) {
      return element.value;
    }
    return "";
  };
  historyErrors.clear();
  const result = await invoke<SaveResult>("save_edit", {
    edit: {
      entry_id: entryId,
      subject_line: value("subject_line"),
      platform: form.dataset.eodOnly === "true" ? "" : value("platform"),
      minutes: form.dataset.eodOnly === "true" ? "" : value("minutes"),
      task_type: form.dataset.eodOnly === "true" ? "" : value("task_type"),
      notes: value("notes"),
      eod_only: form.dataset.eodOnly === "true",
      work_date: value("work_date").includes("-") && value("work_date").length === 10 && value("work_date")[4] === "-"
        ? inputDateToSheet(value("work_date"))
        : value("work_date"),
      acknowledge_daily_warning: acknowledge,
    },
  });
  if (result.kind === "saved") {
    editingId = "";
    banner = null;
    await refreshSession();
    await loadHistory();
    return;
  }
  if (result.kind === "invalid") {
    for (const error of result.errors) {
      historyErrors.set(error.field, error.message);
    }
    paintHistory();
    return;
  }
  if (result.kind === "needs_confirmation") {
    banner = {
      tone: "warn",
      title: result.limit.headline ?? "Approaching 9-hour limit",
      body: `${formatMinutes(result.limit.projected_total)} on that day. Save this edit?`,
    };
    paintChrome();
    const row = form.querySelector(".row-actions");
    if (row) {
      row.replaceChildren(
        actionButton("Save", "primary", () => {
          void saveHistoryEdit(entryId, form, true);
        }),
        actionButton("Cancel", "secondary", () => {
          banner = null;
          paintChrome();
          paintHistory();
        }),
      );
    }
    return;
  }
  if (result.kind === "blocked") {
    banner = {
      tone: "error",
      title: "9-hour limit exceeded",
      body: `${formatMinutes(result.limit.projected_total)} on that day. This edit was not saved.`,
    };
    paintChrome();
    return;
  }
  if (result.kind === "failed" || result.kind === "missing_associate") {
    historyNote = result.message;
    paintHistory();
  }
}

async function confirmDelete(entryId: string): Promise<void> {
  const result = await invoke<DeleteResult>("delete_entry", { entryId });
  confirmingDeleteId = "";
  if (result.kind === "failed") {
    historyNote = result.message;
  }
  await loadHistory();
}

async function retryHistoryEntry(entryId: string): Promise<void> {
  try {
    await invoke("retry_entry", { entryId });
    historyNote = "";
  } catch (error) {
    historyNote = errorText(error);
  }
  await loadHistory();
}

function sheetDateToInput(value: string): string {
  const [month, day, year] = value.split("-");
  if (!month || !day || !year) {
    return "";
  }
  return `${year}-${month}-${day}`;
}

function inputDateToSheet(value: string): string {
  const [year, month, day] = value.split("-");
  if (!year || !month || !day) {
    return value;
  }
  return `${month}-${day}-${year}`;
}

async function commitAssociate(confirmUnlisted: boolean, updateExisting: boolean): Promise<void> {
  const result = await invoke<AssociateSave>("save_associate", {
    name: associateName.value,
    confirmUnlisted,
    updateExisting,
  });
  if (result.kind === "saved") {
    associateMessage.className = "ok";
    associateMessage.hidden = false;
    associateMessage.textContent = result.message.trim().length > 0 ? result.message : "Saved.";
    renderAssociateActions("save");
    await refreshSession();
    associateName.value = session?.associate ?? result.name;
    return;
  }
  if (result.kind === "not_in_sheet") {
    associateMessage.className = "error";
    associateMessage.hidden = false;
    associateMessage.textContent = "This name is not in the sheet yet";
    renderAssociateActions("confirm");
    return;
  }
  if (result.kind === "not_checked") {
    associateMessage.className = "error";
    associateMessage.hidden = false;
    associateMessage.textContent = result.message;
    renderAssociateActions("confirm");
    return;
  }
  if (result.kind === "confirm_rename") {
    associateMessage.className = "error";
    associateMessage.hidden = false;
    const prefix = result.message ? `${result.message} ` : "";
    associateMessage.textContent = `${prefix}Update all ${result.count} entries to the new name?`;
    renderAssociateActions("rename");
    return;
  }
  associateMessage.className = "error";
  associateMessage.hidden = false;
  associateMessage.textContent = result.message;
}

async function saveSettings(): Promise<void> {
  settingsStatus.hidden = true;
  settingsStatus.textContent = "";
  try {
    await invoke("save_connection", {
      email: accountEmail.value,
      sheetLink: sheetLink.value,
    });
    if (accountKey.value.trim().length > 0) {
      await invoke("store_key", { keyJson: accountKey.value });
      accountKey.value = "";
      keyField.hidden = true;
    }
  } catch (error) {
    settingsStatus.className = "error";
    settingsStatus.hidden = false;
    settingsStatus.textContent = errorText(error);
    return;
  }
  await refreshSession();
  paintKeyStatus();
  shareNote.textContent = session?.share_instructions ?? "";
  await commitAssociate(false, false);
  if (!associateMessage.hidden && associateMessage.className === "error") {
    settingsStatus.className = "ok";
    settingsStatus.hidden = false;
    settingsStatus.textContent = "Connection saved. Confirm the associate name to finish.";
    return;
  }
  settingsStatus.className = "ok";
  settingsStatus.hidden = false;
  settingsStatus.textContent = "Saved.";
}

function paintKeyStatus(): void {
  const saved = session?.key_saved === true;
  keyStatus.textContent = saved
    ? "Service account key is saved on this computer."
    : session?.email
      ? "Paste the service account key again. The email and sheet link are still saved."
      : "No service account key saved yet.";
  replaceKey.hidden = !saved;
  replaceKey.textContent = "Replace key";
  if (!saved) {
    keyField.hidden = false;
  }
}

function selectTheme(choice: ThemeChoice): void {
  document.querySelectorAll<HTMLInputElement>('input[name="theme"]').forEach((input) => {
    input.checked = input.value === choice;
  });
}

function setHeaderMode(mode: "entry" | "reminders" | "history" | "settings" | "eod"): void {
  summaryButton.setAttribute("aria-pressed", mode === "eod" ? "true" : "false");
  historyButton.setAttribute("aria-pressed", mode === "history" ? "true" : "false");
  settingsButton.setAttribute("aria-pressed", mode === "settings" ? "true" : "false");
}

function revealView(next: "entry" | "reminders" | "history" | "settings" | "eod"): void {
  if (currentView === next) {
    return;
  }
  currentView = next;
  if (reduceMotion) {
    return;
  }
  panel.classList.remove("is-entering");
  void panel.offsetWidth;
  panel.classList.add("is-entering");
}

async function refreshSession(): Promise<void> {
  try {
    session = await invoke<Session>("session");
  } catch (error) {
    banner = { tone: "error", title: "Could not open the local log", body: errorText(error) };
  }
  paint();
  if (panel.classList.contains("is-settings") && !connectionDirty) {
    keepConnection(session);
    paintKeyStatus();
  }
}

function statusLabel(status: string): string {
  if (status === "synced") {
    return "Synced";
  }
  if (status === "needs_review") {
    return "Needs review";
  }
  return "Queued";
}

function actionButton(label: string, tone: "primary" | "secondary", onClick: () => void): HTMLButtonElement {
  const button = document.createElement("button");
  button.type = "button";
  button.className = tone;
  button.textContent = label;
  button.addEventListener("click", onClick);
  return button;
}

function errorText(error: unknown): string {
  if (typeof error === "string") {
    return error;
  }
  if (error instanceof Error) {
    return error.message;
  }
  return "The request could not be completed.";
}

function paintTasks(): void {
  const multi = drafts.length > 1;
  tasks.className = multi ? "tasks multi" : "tasks";
  tasks.replaceChildren();
  drafts.forEach((draft, index) => {
    const card = document.createElement("article");
    card.className = "card";
    if (multi) {
      const head = document.createElement("div");
      head.className = "card-head";
      const title = document.createElement("span");
      title.textContent = `Task ${index + 1}`;
      const remove = document.createElement("button");
      remove.type = "button";
      remove.className = "icon-remove";
      remove.title = "Remove task";
      remove.setAttribute("aria-label", "Remove task");
      remove.append(trashIcon());
      remove.addEventListener("click", () => {
        drafts.splice(index, 1);
        if (drafts.length === 0) {
          drafts = [blankDraft()];
        }
        errors = [];
        banner = null;
        paint();
      });
      head.append(title, remove);
      card.append(head);
    }
    card.append(subjectRow(draft, index), entryFields(draft, index), notesField(draft), flagRow(draft, index));
    tasks.append(card);
  });
  if (pendingFocus !== null) {
    const card = tasks.querySelectorAll(".card")[pendingFocus];
    pendingFocus = null;
    if (card instanceof HTMLElement) {
      card.classList.add("is-new");
      const input = card.querySelector('input[data-field="minutes"]');
      if (input instanceof HTMLInputElement) {
        input.focus();
      }
    }
  }
}

function paintActions(): void {
  actions.replaceChildren();
  if (shortcutNote) {
    actions.append(bannerElement("note", "Shortcut", shortcutNote));
  }
  if (importNote) {
    const note = document.createElement("p");
    note.className = "muted";
    note.textContent = importNote;
    actions.append(note);
  }
  if (session?.notice) {
    actions.append(bannerElement("note", "Sheet sync", session.notice));
  }
  if (banner && (banner.tone === "warn" || banner.tone === "block" || banner.tone === "error")) {
    actions.append(bannerElement(banner.tone, banner.title, banner.body));
  }

  const row = document.createElement("div");
  row.className = "action-row";
  const add = document.createElement("button");
  add.type = "button";
  add.className = "text add-task";
  add.append(plusIcon(), document.createTextNode("Add another task"));
  add.addEventListener("click", () => {
    const draft = blankDraft();
    if (atatOn && drafts[0]) {
      copyShared(draft, drafts[0]);
    }
    drafts.push(draft);
    pendingFocus = drafts.length - 1;
    banner = null;
    paint();
  });

  const save = document.createElement("button");
  save.type = "button";
  save.className = "primary";
  const confirmingWarning = banner?.tone === "warn";
  const label = drafts.length > 1 ? "Save all tasks" : "Save";
  save.textContent = label;
  save.disabled = saving || banner?.tone === "block";
  save.addEventListener("click", () => {
    void onSave(confirmingWarning);
  });
  const group = document.createElement("div");
  group.className = "save-group";
  if (confirmingWarning) {
    const cancel = document.createElement("button");
    cancel.type = "button";
    cancel.className = "secondary";
    cancel.textContent = "Cancel";
    cancel.addEventListener("click", () => {
      banner = null;
      paint();
    });
    group.append(cancel);
  }
  group.append(save);
  row.append(add, group);
  actions.append(row);
}

async function onSave(acknowledge: boolean): Promise<void> {
  if (saving) {
    return;
  }
  const save = actions.querySelector("button.primary");
  if (!(save instanceof HTMLButtonElement)) {
    return;
  }
  const count = drafts.length;
  const payload = drafts.map((draft) => ({
    subject_line: draft.subject,
    platform: draft.eodOnly ? "" : draft.platform,
    minutes: draft.eodOnly ? "" : draft.minutes,
    task_type: draft.eodOnly ? "" : draft.taskType,
    notes: draft.notes,
    eod_only: draft.eodOnly,
  }));
  saving = true;
  save.disabled = true;
  lockSaveWidth(save, savedLabel(count));
  if (!reduceMotion) {
    save.animate([{ transform: "scale(1)" }, { transform: "scale(0.97)" }], {
      duration: 80,
      easing: "ease-out",
      fill: "forwards",
    });
    await wait(80);
    save.getAnimations().forEach((animation) => animation.cancel());
  }
  showSaveSpinner(save);
  let result: SaveResult;
  try {
    const pendingSave = invoke<SaveResult>("save_tasks", {
      tasks: payload,
      acknowledgeDailyWarning: acknowledge,
    });
    const [settled] = await Promise.all([pendingSave, wait(reduceMotion ? 0 : 200)]);
    result = settled;
  } catch (error) {
    saving = false;
    banner = {
      tone: "error",
      title: "Could not save",
      body: error instanceof Error ? error.message : "The save could not be completed.",
    };
    paint();
    shakeSaveButton();
    return;
  }
  if (result.kind === "saved") {
    errors = [];
    banner = null;
    const pending = result.pending !== false;
    showSavedFace(save, savedLabel(count), pending);
    if (pending) {
      showPendingNote();
    }
    await wait(reduceMotion ? 80 : 250);
    await playSavedLeave();
    saving = false;
    await closePanel(true, true);
    return;
  }
  saving = false;
  if (result.kind === "invalid") {
    errors = result.errors;
    paint();
    focusFirstInvalid();
    shakeSaveButton();
    return;
  }
  if (result.kind === "missing_associate") {
    await openSettings();
    associateMessage.hidden = false;
    associateMessage.textContent = "Enter your associate name before the first save.";
    associateName.focus();
    return;
  }
  if (result.kind === "needs_confirmation") {
    banner = {
      tone: "warn",
      title: result.limit.headline ?? "Approaching 9-hour limit",
      body: `${formatMinutes(result.limit.current_total)} logged, ${formatMinutes(result.limit.new_minutes)} new, ${formatMinutes(result.limit.projected_total)} projected, ${formatMinutes(result.limit.remaining_minutes)} left.`,
    };
    paint();
    return;
  }
  if (result.kind === "blocked") {
    banner = {
      tone: "block",
      title: result.limit.headline ?? "9-hour limit exceeded",
      body: `${formatMinutes(result.limit.current_total)} logged, ${formatMinutes(result.limit.new_minutes)} new, ${formatMinutes(result.limit.projected_total)} projected, ${formatMinutes(result.limit.overage_minutes)} over. Lower the minutes or remove a task.`,
    };
    paint();
    shakeSaveButton();
    return;
  }
  banner = { tone: "error", title: "Could not save", body: result.message };
  paint();
  shakeSaveButton();
}

function savedLabel(count: number): string {
  return count > 1 ? `Saved ${count} tasks` : "Saved";
}

function lockSaveWidth(button: HTMLButtonElement, label: string): void {
  const probe = button.cloneNode(false) as HTMLButtonElement;
  probe.className = "primary is-saved";
  probe.style.position = "absolute";
  probe.style.visibility = "hidden";
  probe.style.width = "auto";
  probe.append(saveCheck(), document.createTextNode(label));
  button.parentElement?.append(probe);
  const width = Math.max(button.getBoundingClientRect().width, probe.getBoundingClientRect().width);
  probe.remove();
  button.style.width = `${Math.ceil(width)}px`;
}

function showSaveSpinner(button: HTMLButtonElement): void {
  button.className = "primary is-saving";
  button.replaceChildren();
  const spinner = document.createElement("span");
  spinner.className = "save-spinner";
  spinner.setAttribute("aria-hidden", "true");
  button.append(spinner);
  button.setAttribute("aria-label", "Saving");
}

function showSavedFace(button: HTMLButtonElement, label: string, pending: boolean): void {
  button.className = pending ? "primary is-pending" : "primary is-saved";
  const mark = saveCheck();
  button.replaceChildren(mark, document.createTextNode(label));
  button.setAttribute("aria-label", label);
  const path = mark.querySelector(".save-check-path");
  if (!(path instanceof SVGPathElement)) {
    return;
  }
  if (reduceMotion) {
    path.style.strokeDashoffset = "0";
    return;
  }
  path.animate([{ strokeDashoffset: "1" }, { strokeDashoffset: "0" }], {
    duration: 250,
    easing: "ease-out",
    fill: "forwards",
  });
}

function showPendingNote(): void {
  const group = actions.querySelector(".save-group");
  if (!group || group.querySelector(".save-pending")) {
    return;
  }
  const note = document.createElement("p");
  note.className = "save-pending";
  note.textContent = "Saved – will sync";
  group.append(note);
}

function shakeSaveButton(): void {
  if (reduceMotion) {
    return;
  }
  const save = actions.querySelector("button.primary");
  if (!(save instanceof HTMLButtonElement)) {
    return;
  }
  save.animate(
    [
      { transform: "translateX(0)", offset: 0 },
      { transform: "translateX(-4px)", offset: 0.125 },
      { transform: "translateX(4px)", offset: 0.375 },
      { transform: "translateX(-4px)", offset: 0.625 },
      { transform: "translateX(4px)", offset: 0.875 },
      { transform: "translateX(0)", offset: 1 },
    ],
    { duration: 200, easing: "linear" },
  );
}

async function playSavedLeave(): Promise<void> {
  const cards = Array.from(tasks.querySelectorAll(".card")).filter((card): card is HTMLElement => card instanceof HTMLElement);
  if (reduceMotion) {
    tasks.animate([{ opacity: 1 }, { opacity: 0 }], { duration: 120, fill: "forwards" });
    await wait(120);
    return;
  }
  for (const card of cards) {
    card.animate(
      [
        { opacity: 1, transform: "translateY(0)" },
        { opacity: 0, transform: "translateY(-7px)" },
      ],
      { duration: 200, easing: "cubic-bezier(0.16, 1, 0.3, 1)", fill: "forwards" },
    );
  }
  await wait(200);
}

function saveCheck(): SVGSVGElement {
  const icon = svg(
    '<path class="save-check-path" pathLength="1" d="M3.5 8.2l3 3 6-6.4" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>',
  );
  icon.classList.add("save-check");
  return icon;
}

function wait(ms: number): Promise<void> {
  return new Promise((resolve) => {
    window.setTimeout(resolve, ms);
  });
}

function loadCues(): CueStore {
  return readCueStore(localStorage.getItem(CUE_KEY));
}

function persistCues(): void {
  localStorage.setItem(CUE_KEY, JSON.stringify(cues));
  paintReminderList();
  paintWater();
}

function paintReminderList(): void {
  const list = required<HTMLElement>("#reminder-list");
  required<HTMLElement>("#reminder-count-label").textContent = `My Reminders (${cues.reminders.length})`;
  list.replaceChildren();
  const now = new Date();
  for (const reminder of cues.reminders) {
    const row = document.createElement("div");
    row.className = "reminder-row";
    const copy = document.createElement("div");
    copy.className = "reminder-copy";
    const line = document.createElement("strong");
    line.textContent = reminder.line;
    const when = document.createElement("span");
    const instant = reminderInstant(reminder, now);
    when.textContent = reminderStatus(reminder, instant, now);
    copy.append(line, when);
    const remove = document.createElement("button");
    remove.type = "button";
    remove.className = "secondary";
    remove.textContent = "Remove";
    remove.addEventListener("click", () => {
      cues.reminders = cues.reminders.filter((item) => item.id !== reminder.id);
      delete cues.acknowledged[reminder.id];
      if (activeCue?.kind === "reminder" && activeCue.reminder.id === reminder.id) {
        dismissCue();
      }
      persistCues();
    });
    row.append(copy, remove);
    list.append(row);
  }
}

function reminderStatus(reminder: Reminder, instant: Date, now: Date): string {
  const stamp = `${formatIstStamp(instant)} · ${formatDeviceTime(instant, now)}`;
  if (reminder.done) {
    return `Done · ${stamp}`;
  }
  if (reminder.snoozeUntil !== null && reminder.snoozeUntil > now.getTime()) {
    const again = new Intl.DateTimeFormat(undefined, { hour: "numeric", minute: "2-digit" }).format(
      new Date(reminder.snoozeUntil),
    );
    return `Again at ${again} · ${stamp}`;
  }
  return stamp;
}

function paintWater(): void {
  const next = required<HTMLElement>("#water-next");
  const hours = required<HTMLInputElement>("#water-hours");
  const enabled = required<HTMLInputElement>("#water-enabled");
  hours.value = String(cues.water.intervalHours);
  enabled.checked = cues.water.enabled;
  if (!cues.water.enabled || cues.water.nextAt === null) {
    next.textContent = "Water breaks are off.";
    return;
  }
  const when = new Intl.DateTimeFormat(undefined, {
    hour: "numeric",
    minute: "2-digit",
  }).format(new Date(cues.water.nextAt));
  next.textContent = `Next water break at ${when} on this computer.`;
}

function reminderMessage(text: string): void {
  const message = required<HTMLElement>("#reminder-message");
  message.hidden = text.length === 0;
  message.textContent = text;
}

function seedReminderForm(): void {
  const date = required<HTMLInputElement>("#reminder-date");
  const time = required<HTMLInputElement>("#reminder-time");
  const when = readReminderWhen();
  const ahead = when
    ? istWallToInstant(when, when.hour, when.minute).getTime() > Date.now()
    : false;
  if (!ahead) {
    const parts = istParts(new Date(Date.now() + 60 * 60 * 1000));
    date.value = `${parts.year}-${String(parts.month).padStart(2, "0")}-${String(parts.day).padStart(2, "0")}`;
    time.value = `${String(parts.hour).padStart(2, "0")}:${String(parts.minute).padStart(2, "0")}`;
  }
  paintReminderPreview();
}

function readReminderWhen(): { year: number; month: number; day: number; hour: number; minute: number } | null {
  const date = /^(\d{4})-(\d{2})-(\d{2})$/.exec(required<HTMLInputElement>("#reminder-date").value);
  const time = /^(\d{2}):(\d{2})$/.exec(required<HTMLInputElement>("#reminder-time").value);
  if (!date || !time) {
    return null;
  }
  const hour = Number(time[1]);
  const minute = Number(time[2]);
  if (hour > 23 || minute > 59) {
    return null;
  }
  return {
    year: Number(date[1]),
    month: Number(date[2]),
    day: Number(date[3]),
    hour,
    minute,
  };
}

function paintReminderPreview(): void {
  const note = required<HTMLElement>("#reminder-local");
  const when = readReminderWhen();
  if (!when) {
    note.classList.remove("is-past");
    note.textContent = "Choose a date and time in India Standard Time.";
    return;
  }
  const instant = istWallToInstant(when, when.hour, when.minute);
  const local = formatDeviceTime(instant, new Date());
  const past = instant.getTime() <= Date.now();
  note.classList.toggle("is-past", past);
  note.textContent = past
    ? `${formatIstStamp(instant)} is ${local}. That time has already passed.`
    : `Opens at ${local}. ${formatIstStamp(instant)}.`;
}

function addReminder(): void {
  const line = required<HTMLInputElement>("#reminder-line").value.trim();
  const when = readReminderWhen();
  if (!line) {
    reminderMessage("Write the reminder subject first.");
    return;
  }
  if (!when) {
    reminderMessage("Choose a date and time in India Standard Time.");
    return;
  }
  const instant = istWallToInstant(when, when.hour, when.minute);
  if (instant.getTime() <= Date.now()) {
    reminderMessage(`${formatIstStamp(instant)} is ${formatDeviceTime(instant, new Date())}. That time has already passed, so choose a later time. The reminder opens then, not when you save.`);
    return;
  }
  const reminder: Reminder = {
    id: crypto.randomUUID(),
    line,
    istYear: when.year,
    istMonth: when.month,
    istDay: when.day,
    istHour: when.hour,
    istMinute: when.minute,
    repeats: false,
    done: false,
    snoozeUntil: null,
  };
  cues.reminders.push(reminder);
  required<HTMLInputElement>("#reminder-line").value = "";
  reminderMessage("");
  persistCues();
}

function bindCues(): void {
  paintReminderList();
  paintWater();
  seedReminderForm();
  required<HTMLButtonElement>("#tab-log").addEventListener("click", () => {
    if (activeCue) {
      focusCueOk();
      return;
    }
    showEntry();
    scheduleFit();
  });
  required<HTMLButtonElement>("#tab-reminders").addEventListener("click", () => {
    if (activeCue) {
      focusCueOk();
      return;
    }
    showReminders();
  });
  required<HTMLInputElement>("#reminder-date").addEventListener("input", paintReminderPreview);
  required<HTMLInputElement>("#reminder-time").addEventListener("input", paintReminderPreview);
  required<HTMLButtonElement>("#add-reminder").addEventListener("click", addReminder);
  required<HTMLButtonElement>("#cue-ok").addEventListener("click", acknowledgeCue);
  required<HTMLButtonElement>("#cue-again").addEventListener("click", snoozeCue);
  required<HTMLInputElement>("#water-enabled").addEventListener("change", () => {
    cues.water.enabled = required<HTMLInputElement>("#water-enabled").checked;
    cues.water = armWater(cues.water, new Date());
    persistCues();
  });
  required<HTMLInputElement>("#water-hours").addEventListener("change", () => {
    cues.water.intervalHours = clampHours(Number(required<HTMLInputElement>("#water-hours").value));
    cues.water = armWater(cues.water, new Date());
    persistCues();
  });
  window.setInterval(tickCues, 20_000);
  tickCues();
}

function cueIdentity(cue: NonNullable<typeof activeCue>): string {
  if (cue.kind === "water") {
    return waterKey(cues.water.nextAt);
  }
  return reminderKey(cue.reminder);
}

function dueCueKeys(now: Date): string[] {
  const keys = dueReminders(cues, now).map((reminder) => reminderKey(reminder));
  if (waterIsDue(cues, now)) {
    keys.push(waterKey(cues.water.nextAt));
  }
  if (activeCue) {
    keys.push(cueIdentity(activeCue));
  }
  return keys;
}

function noteShownByUser(): void {
  const wasHidden = hiddenByUser;
  hiddenByUser = false;
  parkedCueKeys.clear();
  if (activeCue) {
    cueRevealed = true;
    return;
  }
  if (wasHidden) {
    tickCues();
  }
}

function retireClosedCue(): void {
  activeCue = null;
  cueRevealed = false;
  required<HTMLElement>("#cue").hidden = true;
  panel.classList.remove("is-cue");
}

function tickCues(): void {
  const now = new Date();
  if (hiddenByUser) {
    const fresh = dueCueKeys(now).some((key) => !parkedCueKeys.has(key));
    if (!fresh) {
      return;
    }
    hiddenByUser = false;
  }
  if (activeCue && parkedCueKeys.has(cueIdentity(activeCue))) {
    retireClosedCue();
  }
  if (activeCue) {
    void revealCue();
    return;
  }
  const next = cueToOpen(cues, now, parkedCueKeys);
  if (next?.kind === "reminder") {
    activeCue = { kind: "reminder", reminder: next.reminder };
    showCue();
    return;
  }
  if (next?.kind === "water") {
    activeCue = { kind: "water" };
    showCue();
  }
}

function showCue(): void {
  if (!activeCue) {
    return;
  }
  const card = required<HTMLElement>("#cue-card");
  const title = required<HTMLElement>("#cue-title");
  const line = required<HTMLElement>("#cue-line");
  const detail = required<HTMLElement>("#cue-detail");
  const art = required<HTMLElement>("#cue-art");
  const again = required<HTMLButtonElement>("#cue-again");
  art.replaceChildren();
  if (activeCue.kind === "reminder") {
    card.dataset.kind = "reminder";
    title.textContent = "Reminder";
    line.hidden = false;
    line.textContent = activeCue.reminder.line;
    detail.hidden = true;
    again.hidden = false;
    art.append(bellArt());
  } else {
    card.dataset.kind = "water";
    title.textContent = "Time for a water break.";
    line.hidden = true;
    detail.hidden = false;
    detail.textContent = "Drink some water and stay refreshed.";
    again.hidden = true;
    art.append(dropArt());
  }
  required<HTMLElement>("#cue").hidden = false;
  panel.classList.add("is-cue");
  cueRevealed = false;
  void invoke("hold_panel", { held: true }).catch(() => undefined);
  void revealCue();
  scheduleFit();
  focusCueOk();
}

function focusCueOk(): void {
  const ok = required<HTMLButtonElement>("#cue-ok");
  if ("focusVisible" in HTMLElement.prototype) {
    ok.focus({ focusVisible: true } as FocusOptions);
    return;
  }
  ok.focus();
}

async function revealCue(): Promise<void> {
  if (hiddenByUser || !activeCue || cueRevealed) {
    return;
  }
  cueRevealed = true;
  try {
    const window = getCurrentWindow();
    await window.show();
    await window.unminimize();
    await window.setFocus();
  } catch {
    cueRevealed = true;
  }
}

function acknowledgeCue(): void {
  if (!activeCue) {
    return;
  }
  const now = new Date();
  if (activeCue.kind === "reminder") {
    const cue = activeCue;
    const reminder = cues.reminders.find((item) => item.id === cue.reminder.id);
    if (reminder) {
      reminder.snoozeUntil = null;
      if (reminder.repeats) {
        cues.acknowledged[reminder.id] = istDateKey(now);
      } else {
        reminder.done = true;
      }
    }
  } else {
    cues.water.nextAt = now.getTime() + cues.water.intervalHours * 60 * 60 * 1000;
  }
  dismissCue();
  persistCues();
  tickCues();
}

function snoozeCue(): void {
  if (activeCue?.kind !== "reminder") {
    return;
  }
  const cue = activeCue;
  const reminder = cues.reminders.find((item) => item.id === cue.reminder.id);
  if (reminder) {
    reminder.snoozeUntil = Date.now() + SNOOZE_MINUTES * 60 * 1000;
  }
  dismissCue();
  persistCues();
}

function dismissCue(): void {
  activeCue = null;
  cueRevealed = false;
  required<HTMLElement>("#cue").hidden = true;
  panel.classList.remove("is-cue");
  void invoke("hold_panel", { held: false }).catch(() => undefined);
  scheduleFit();
}

function sparkle(): string {
  return '<path class="spark" d="M58 12l1.3 3.4 3.4 1.3-3.4 1.3L58 21.4 56.7 18 53.3 16.7 56.7 15.4z"/>';
}

function dropArt(): SVGSVGElement {
  const icon = svg(
    `<path class="face" d="M32 8c0 0-14 16-14 28a14 14 0 0 0 28 0C46 24 32 8 32 8z"/><circle class="feature" cx="26.5" cy="36" r="1.6"/><circle class="feature" cx="37.5" cy="36" r="1.6"/><path d="M27 42.5c1.8 2 5.2 2 7 0" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>${sparkle()}`,
  );
  icon.setAttribute("viewBox", "0 0 68 64");
  icon.classList.add("cue-character");
  return icon;
}

function bellArt(): SVGSVGElement {
  const icon = svg(
    `<path class="face" d="M32 10a3 3 0 0 0-3 3v1.6C21 16.2 16 22 16 29v8l-3 4h38l-3-4v-8c0-7-5-12.8-13-14.4V13a3 3 0 0 0-3-3z"/><path d="M27 42.5a5 5 0 0 0 10 0" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/>${sparkle()}`,
  );
  icon.setAttribute("viewBox", "0 0 68 64");
  icon.classList.add("cue-character");
  return icon;
}

async function closePanel(gentle = false, clearForm = false): Promise<void> {
  if (clearForm) {
    saving = false;
    banner = null;
    errors = [];
    importNote = "";
    atatOn = false;
    drafts = [blankDraft()];
  }
  if (panel.classList.contains("is-closing")) {
    if (clearForm) {
      paint();
    }
    return;
  }
  hiddenByUser = true;
  parkedCueKeys = new Set(dueCueKeys(new Date()));
  cueRevealed = false;
  panel.classList.add("is-closing");
  void invoke("hold_panel", { held: false }).catch(() => undefined);
  if (gentle && reduceMotion) {
    panel.animate([{ opacity: 1 }, { opacity: 0 }], { duration: 160, fill: "forwards" });
  }
  const delay = gentle ? (reduceMotion ? 80 : 220) : 0;
  window.setTimeout(() => {
    void invoke("hide_panel");
    panel.classList.remove("is-closing", "is-success");
    panel.style.removeProperty("opacity");
    paint();
  }, delay);
}

function subjectRow(draft: Draft, index: number): HTMLElement {
  const row = document.createElement("div");
  row.className = "subject-row";
  row.append(
    field("Subject line", "text", draft.subject, "subject_line", index, (value) => {
      draft.subject = value;
    }),
  );
  return row;
}

function flagRow(draft: Draft, index: number): HTMLElement {
  const row = document.createElement("div");
  row.className = "flag-row";
  row.append(
    eodToggle(draft.eodOnly, (checked) => {
      draft.eodOnly = checked;
      paint();
    }),
  );
  if (index === 0) {
    row.append(atatToggle());
  }
  return row;
}

function eodToggle(checked: boolean, onChange: (checked: boolean) => void): HTMLElement {
  const wrap = document.createElement("div");
  wrap.className = "eod-toggle";
  const label = document.createElement("label");
  const input = document.createElement("input");
  input.type = "checkbox";
  input.checked = checked;
  input.addEventListener("change", () => {
    onChange(input.checked);
  });
  label.append(input, bookIcon(), document.createTextNode("EOD"));
  const info = document.createElement("button");
  info.type = "button";
  info.className = "eod-info";
  info.setAttribute("aria-label", "About EOD only");
  info.title = "EOD only. This task stays on this computer and is left out of the Google Sheet.";
  info.textContent = "i";
  wrap.append(label, info);
  return wrap;
}

function bookIcon(): SVGSVGElement {
  return svg(
    '<path d="M3.2 3.2h4.1c.7.6 1.5.9 2.3.9s1.6-.3 2.3-.9h4.1V13H9.6c-.7.5-1.5.8-2.3.8s-1.6-.3-2.3-.8H3.2V3.2z" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"/><path d="M8 4.1v9.7" fill="none" stroke="currentColor" stroke-width="1.3"/>',
  );
}

function field(
  label: string,
  type: string,
  value: string,
  key: FieldError["field"],
  index: number,
  onInput: (value: string) => void,
): HTMLElement {
  const wrap = document.createElement("label");
  wrap.className = "field";
  if (key === "subject_line") {
    wrap.classList.add("subject-field");
  }
  const caption = document.createElement("span");
  caption.textContent = label;
  const input = document.createElement("input");
  input.type = type;
  input.value = value;
  input.dataset.field = key;
  input.title = key === "subject_line" ? value : "";
  input.autocomplete = "off";
  input.spellcheck = false;
  input.addEventListener("input", () => {
    onInput(input.value);
    if (key === "subject_line") {
      input.title = input.value;
    }
    dismissFieldError(wrap, index, key);
    paintChrome();
    if (key === "minutes") {
      paintActions();
    }
  });
  wrap.append(caption, input, errorLine(index, key));
  if (key === "subject_line") {
    attachProof(input, "subject", scopedIgnore(drafts[index]?.ignored ?? new Set(), "subject"));
  }
  if (hasError(index, key)) {
    wrap.classList.add("invalid");
  }
  return wrap;
}

const PLATFORM_OPTIONS = [
  "Facebook",
  "CM360",
  "DV360",
  "GoogleAds",
  "Multiplatform",
  "None",
  "Spreadsheet",
  "Excel",
  "YouTube",
  "Website",
];

const TASK_TYPE_OPTIONS = [
  "Client Call",
  "Trafficking",
  "QA",
  "Pulled Preview Links",
  "Preview Link QA",
  "Floodlight",
  "Training",
  "Reporting",
  "Operations",
  "Optimization",
  "Campaign Trafficking",
  "Campaign QA",
];

function choiceList(fromSheet: string[] | undefined, known: string[]): string[] {
  const merged = [...(fromSheet ?? [])];
  for (const name of known) {
    const present = merged.some((option) => option.trim().toLowerCase() === name.toLowerCase());
    if (!present) {
      merged.push(name);
    }
  }
  return merged;
}

function entryFields(draft: Draft, index: number): HTMLElement {
  const row = document.createElement("div");
  row.className = "entry-row";
  row.hidden = draft.eodOnly;
  row.append(
    selectField(
      "Platform",
      draft.platform,
      choiceList(session?.platforms, PLATFORM_OPTIONS),
      "platform",
      index,
      (value) => {
      onSharedEdit(index, "platform", value);
    },
    ),
    field("Minutes", "text", draft.minutes, "minutes", index, (value) => {
      onSharedEdit(index, "minutes", value);
    }),
    selectField(
      "Task type",
      draft.taskType,
      choiceList(session?.task_types, TASK_TYPE_OPTIONS),
      "task_type",
      index,
      (value) => {
        onSharedEdit(index, "taskType", value);
      },
    ),
  );
  return row;
}

function atatToggle(): HTMLElement {
  const wrap = document.createElement("div");
  wrap.className = "eod-toggle";
  const label = document.createElement("label");
  const input = document.createElement("input");
  input.type = "checkbox";
  input.checked = atatOn;
  input.addEventListener("change", () => {
    if (input.checked) {
      enableAtat();
    } else {
      disableAtat();
    }
    paint();
  });
  label.append(input, layersIcon(), document.createTextNode("ATAT"));
  const info = document.createElement("button");
  info.type = "button";
  info.className = "eod-info";
  info.setAttribute("aria-label", "About ATAT");
  info.title = "Auto-apply Platform, Minutes, Task Type & Notes to all current tasks.";
  info.textContent = "i";
  wrap.append(label, info);
  return wrap;
}

function enableAtat(): void {
  atatOn = true;
  const source = drafts[0];
  if (!source) {
    return;
  }
  for (let index = 1; index < drafts.length; index += 1) {
    copyShared(drafts[index], source);
  }
}

function disableAtat(): void {
  atatOn = false;
  for (let index = 1; index < drafts.length; index += 1) {
    const draft = drafts[index];
    if (draft.atatOwned.platform) {
      draft.platform = "";
    }
    if (draft.atatOwned.minutes) {
      draft.minutes = "";
    }
    if (draft.atatOwned.taskType) {
      draft.taskType = "";
    }
    if (draft.atatOwned.notes) {
      draft.notes = "";
    }
    draft.atatOwned = blankOwned();
  }
}

function copyShared(draft: Draft, source: Draft): void {
  draft.platform = source.platform;
  draft.minutes = source.minutes;
  draft.taskType = source.taskType;
  draft.notes = source.notes;
  draft.atatOwned = { platform: true, minutes: true, taskType: true, notes: true };
}

function onSharedEdit(index: number, field: SharedField, value: string): void {
  const draft = drafts[index];
  if (!draft) {
    return;
  }
  draft[field] = value;
  if (applyingAtat) {
    return;
  }
  if (!atatOn || index > 0) {
    if (index > 0) {
      draft.atatOwned[field] = false;
    }
    return;
  }
  for (let next = 1; next < drafts.length; next += 1) {
    if (!drafts[next].atatOwned[field]) {
      continue;
    }
    drafts[next][field] = value;
    syncSharedControl(next, field, value);
  }
}

function syncSharedControl(index: number, field: SharedField, value: string): void {
  const card = tasks.querySelectorAll(".card")[index];
  if (!(card instanceof HTMLElement)) {
    return;
  }
  applyingAtat = true;
  try {
    if (field === "notes") {
      const area = card.querySelector('input[data-field="notes"]');
      if (area instanceof HTMLInputElement && area.value !== value) {
        area.value = value;
        area.dispatchEvent(new Event("input", { bubbles: true }));
      }
      return;
    }
    const key = field === "taskType" ? "task_type" : field;
    const control = card.querySelector(`[data-field="${key}"]`);
    if (control instanceof HTMLInputElement || control instanceof HTMLSelectElement) {
      control.value = value;
    }
  } finally {
    applyingAtat = false;
  }
}

function blankOwned(): Record<SharedField, boolean> {
  return { platform: false, minutes: false, taskType: false, notes: false };
}

function layersIcon(): SVGSVGElement {
  return svg(
    '<path d="M8 2.4 13.2 5.2 8 8 2.8 5.2 8 2.4z" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"/><path d="M2.8 8 8 10.8 13.2 8" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/><path d="M2.8 10.6 8 13.4 13.2 10.6" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/>',
  );
}

function trashIcon(): SVGSVGElement {
  return svg(
    '<path d="M3.2 4.5h9.6M6.2 4.5V3.3h3.6v1.2M4.5 4.5l.5 8.3h6.1l.5-8.3" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>',
  );
}

function selectField(
  label: string,
  value: string,
  options: string[],
  key: FieldError["field"],
  index: number,
  onChange: (value: string) => void,
): HTMLElement {
  const wrap = document.createElement("label");
  wrap.className = "field";
  const caption = document.createElement("span");
  caption.textContent = label;
  const select = document.createElement("select");
  select.dataset.field = key;
  const placeholder = document.createElement("option");
  placeholder.value = "";
  placeholder.textContent = "Choose";
  select.append(placeholder);
  for (const option of options) {
    const item = document.createElement("option");
    item.value = option;
    item.textContent = option;
    select.append(item);
  }
  select.value = value;
  select.addEventListener("change", () => {
    onChange(select.value);
    dismissFieldError(wrap, index, key);
  });
  wrap.append(caption, select, errorLine(index, key));
  if (hasError(index, key)) {
    wrap.classList.add("invalid");
  }
  return wrap;
}

function notesField(draft: Draft): HTMLElement {
  const wrap = document.createElement("label");
  wrap.className = "field";
  const caption = document.createElement("span");
  caption.textContent = "Notes";
  const input = document.createElement("input");
  input.type = "text";
  input.placeholder = "Enter notes...";
  input.value = draft.notes;
  input.dataset.field = "notes";
  input.autocomplete = "off";
  input.spellcheck = false;
  input.addEventListener("input", () => {
    const index = drafts.indexOf(draft);
    onSharedEdit(index < 0 ? 0 : index, "notes", input.value);
  });
  wrap.append(caption, input);
  attachProof(input, "notes", scopedIgnore(draft.ignored, "notes"));
  return wrap;
}

function errorLine(index: number, key: FieldError["field"]): HTMLElement {
  const line = document.createElement("p");
  line.className = "error";
  const message = errors.find((error) => error.task_index === index && error.field === key)?.message;
  line.hidden = !message;
  line.textContent = message ?? "";
  return line;
}

function hasError(index: number, key: FieldError["field"]): boolean {
  return errors.some((error) => error.task_index === index && error.field === key);
}

function dismissFieldError(wrap: HTMLElement, index: number, key: FieldError["field"]): void {
  errors = errors.filter((error) => !(error.task_index === index && error.field === key));
  wrap.classList.remove("invalid");
  const line = wrap.querySelector(".error");
  if (line) {
    line.textContent = "";
    if (line instanceof HTMLElement) {
      line.hidden = true;
    }
  }
  if (banner) {
    banner = null;
    paintChrome();
    paintActions();
  }
}

function focusFirstInvalid(): void {
  const first = errors[0];
  if (!first) {
    return;
  }
  const card = tasks.querySelectorAll(".card")[first.task_index];
  const invalid = card?.querySelector(".invalid input, .invalid select");
  if (invalid instanceof HTMLElement) {
    invalid.focus();
  }
}

function bannerElement(tone: string, title: string, body: string): HTMLElement {
  const box = document.createElement("div");
  box.className = `banner ${tone}`;
  box.setAttribute("role", tone === "note" ? "status" : "alert");
  const heading = document.createElement("h2");
  heading.textContent = title;
  const copy = document.createElement("p");
  copy.textContent = body;
  box.append(heading, copy);
  return box;
}

function focusMinutes(): void {
  const input = tasks.querySelector('input[data-field="minutes"]');
  if (input instanceof HTMLInputElement) {
    input.focus();
    input.select();
  }
}

let fitToken = 0;
let sizeToken = 0;
let pendingHeight = 0;

function scheduleFit(): void {
  const token = ++fitToken;
  window.requestAnimationFrame(() => {
    if (token === fitToken) {
      void fitWindow();
    }
  });
}

function finishWindowSize(): void {
  sizeToken += 1;
  if (pendingHeight > 0) {
    void getCurrentWindow().setSize(new LogicalSize(560, pendingHeight));
  }
}

async function fitWindow(): Promise<void> {
  if (hiddenByUser) {
    return;
  }
  const token = fitToken;
  try {
    const win = getCurrentWindow();
    const monitor = await currentMonitor();
    if (token !== fitToken) {
      return;
    }
    const scale = monitor?.scaleFactor || 1;
    const screenHeight = monitor ? monitor.size.height / scale : 900;
    const maxInner = Math.max(360, Math.floor(screenHeight * 0.8));
    panel.classList.add("is-measuring");
    const natural = panel.offsetHeight;
    panel.classList.remove("is-measuring");
    const floor = panel.classList.contains("is-cue") ? 180 : 360;
    const height = Math.min(Math.max(natural, floor), maxInner);
    const physical = await win.innerSize();
    if (token !== fitToken) {
      return;
    }
    const current = physical.height / scale;
    pendingHeight = height;
    animateWindowHeight(current, height);
  } catch {
    panel.classList.remove("is-measuring");
  }
}

function animateWindowHeight(from: number, to: number): void {
  const target = Math.round(to);
  const startHeight = Math.round(from);
  const win = getCurrentWindow();
  if (reduceMotion || Math.abs(target - startHeight) < 2) {
    sizeToken += 1;
    void win.setSize(new LogicalSize(560, target));
    return;
  }
  const token = ++sizeToken;
  const started = performance.now();
  const duration = 200;
  const step = (now: number) => {
    if (token !== sizeToken) {
      return;
    }
    const progress = Math.min(1, (now - started) / duration);
    const eased = 1 - (1 - progress) ** 3;
    const height = Math.round(startHeight + (target - startHeight) * eased);
    void win.setSize(new LogicalSize(560, height));
    if (progress < 1) {
      window.requestAnimationFrame(step);
    }
  };
  window.requestAnimationFrame(step);
}

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

function formatWorkDate(value: string): string {
  const [month, day, year] = value.split("-");
  const monthIndex = Number(month) - 1;
  const dayNumber = Number(day);
  if (!year || monthIndex < 0 || monthIndex > 11 || !dayNumber) {
    return value;
  }
  return `${MONTHS[monthIndex]} ${dayNumber}, ${year}`;
}

function plusIcon(): HTMLElement {
  const circle = document.createElement("span");
  circle.className = "plus";
  circle.setAttribute("aria-hidden", "true");
  circle.append(svg('<path d="M8 4v8M4 8h8" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>'));
  return circle;
}

function svg(body: string): SVGSVGElement {
  const icon = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  icon.setAttribute("viewBox", "0 0 16 16");
  icon.setAttribute("width", "16");
  icon.setAttribute("height", "16");
  icon.setAttribute("aria-hidden", "true");
  icon.innerHTML = body;
  return icon;
}

function eodDetail(field: HTMLElement, hidden: boolean): HTMLElement {
  field.dataset.eodDetail = "true";
  field.hidden = hidden;
  return field;
}

function pendingMinutes(): number {
  return drafts.reduce((sum, draft) => {
    if (draft.eodOnly) {
      return sum;
    }
    const value = draft.minutes.trim();
    if (!/^\d+$/.test(value)) {
      return sum;
    }
    const parsed = Number(value);
    return parsed > 0 ? sum + parsed : sum;
  }, 0);
}

function bandFor(minutes: number): Session["band"] {
  const warning = session?.warning_minutes ?? 420;
  const limit = target();
  if (minutes > limit) {
    return "exceeded";
  }
  if (minutes >= warning) {
    return "approaching";
  }
  return "normal";
}

function target(): number {
  return session?.target_minutes ?? 540;
}

function formatMinutes(minutes: number): string {
  const whole = Math.max(0, Math.round(minutes));
  const hours = Math.floor(whole / 60);
  const rest = whole % 60;
  if (hours === 0) {
    return `${rest}m`;
  }
  if (rest === 0) {
    return `${hours}h`;
  }
  return `${hours}h ${rest}m`;
}

function blankDraft(): Draft {
  return {
    ignored: new Set(),
    subject: "",
    platform: "",
    minutes: "",
    taskType: "",
    notes: "",
    eodOnly: false,
    atatOwned: blankOwned(),
  };
}

function required<T extends Element>(selector: string): T {
  const element = document.querySelector<T>(selector);
  if (!element) {
    throw new Error(`Missing ${selector}`);
  }
  return element;
}
