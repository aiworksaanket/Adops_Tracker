/** India Standard Time. It does not use daylight saving. */
export const IST_OFFSET_MINUTES = 5 * 60 + 30;

export interface Reminder {
  id: string;
  line: string;
  istYear: number;
  istMonth: number;
  istDay: number;
  istHour: number;
  istMinute: number;
  /** A daily clock time. Dated reminders fire once. */
  repeats: boolean;
  done: boolean;
  snoozeUntil: number | null;
}

export const SNOOZE_MINUTES = 10;

export interface WaterBreak {
  enabled: boolean;
  intervalHours: number;
  nextAt: number | null;
}

export interface CueStore {
  reminders: Reminder[];
  water: WaterBreak;
  /** Reminder id → the IST day already acknowledged, YYYY-MM-DD. */
  acknowledged: Record<string, string>;
}

export function emptyCues(): CueStore {
  return {
    reminders: [],
    water: { enabled: false, intervalHours: 2, nextAt: null },
    acknowledged: {},
  };
}

export interface CalendarDay {
  year: number;
  month: number;
  day: number;
}

export function istCalendar(now: Date): CalendarDay {
  const parts = istParts(now);
  return { year: parts.year, month: parts.month, day: parts.day };
}

export function istParts(now: Date): CalendarDay & { hour: number; minute: number } {
  const parts = new Intl.DateTimeFormat("en-US", {
    timeZone: "Asia/Kolkata",
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
    hourCycle: "h23",
  }).formatToParts(now);
  const read = (type: string) => Number(parts.find((part) => part.type === type)?.value);
  const hour = read("hour");
  return {
    year: read("year"),
    month: read("month"),
    day: read("day"),
    hour: hour === 24 ? 0 : hour,
    minute: read("minute"),
  };
}

export function istDateKey(now: Date): string {
  const day = istCalendar(now);
  return `${day.year}-${String(day.month).padStart(2, "0")}-${String(day.day).padStart(2, "0")}`;
}

/** The UTC instant of a clock time entered in India Standard Time. */
export function istWallToInstant(day: CalendarDay, hour: number, minute: number): Date {
  const utc = Date.UTC(day.year, day.month - 1, day.day, hour, minute, 0, 0);
  return new Date(utc - IST_OFFSET_MINUTES * 60 * 1000);
}

export function reminderInstant(reminder: Reminder, now: Date): Date {
  const day = reminder.repeats
    ? istCalendar(now)
    : { year: reminder.istYear, month: reminder.istMonth, day: reminder.istDay };
  return istWallToInstant(day, reminder.istHour, reminder.istMinute);
}

export function reminderKey(reminder: Pick<Reminder, "id" | "snoozeUntil">): string {
  return `reminder:${reminder.id}:${reminder.snoozeUntil ?? 0}`;
}

export function waterKey(nextAt: number | null): string {
  return `water:${nextAt ?? 0}`;
}

/** The cue to open. A parked cue stays quiet until the user opens the window. */
export function cueToOpen(
  store: CueStore,
  now: Date,
  parked: ReadonlySet<string>,
): { kind: "reminder"; reminder: Reminder } | { kind: "water" } | null {
  const reminder = dueReminders(store, now).find((item) => !parked.has(reminderKey(item)));
  if (reminder) {
    return { kind: "reminder", reminder };
  }
  if (waterIsDue(store, now) && !parked.has(waterKey(store.water.nextAt))) {
    return { kind: "water" };
  }
  return null;
}

export function dueReminders(store: CueStore, now: Date): Reminder[] {
  const key = istDateKey(now);
  return store.reminders.filter((reminder) => {
    if (reminder.done) {
      return false;
    }
    if (reminder.snoozeUntil !== null && reminder.snoozeUntil > now.getTime()) {
      return false;
    }
    if (reminder.repeats && store.acknowledged[reminder.id] === key) {
      return false;
    }
    return reminderInstant(reminder, now).getTime() <= now.getTime();
  });
}

/** A reminder can open only after the converted time. Saving a past time must not open it. */
export function reminderIsAhead(reminder: Pick<Reminder, "istYear" | "istMonth" | "istDay" | "istHour" | "istMinute">, now: Date): boolean {
  return istWallToInstant(
    { year: reminder.istYear, month: reminder.istMonth, day: reminder.istDay },
    reminder.istHour,
    reminder.istMinute,
  ).getTime() > now.getTime();
}

export function readCueStore(raw: string | null): CueStore {
  if (!raw) {
    return emptyCues();
  }
  try {
    const parsed = JSON.parse(raw) as Partial<CueStore>;
    const reminders = Array.isArray(parsed.reminders) ? parsed.reminders : [];
    const water = parsed.water;
    const acknowledged =
      parsed.acknowledged && typeof parsed.acknowledged === "object" ? parsed.acknowledged : {};
    return {
      reminders: reminders.flatMap((item) => {
        const reminder = normalizeReminder(item);
        return reminder ? [reminder] : [];
      }),
      water: {
        enabled: Boolean(water?.enabled),
        intervalHours: clampHours(water?.intervalHours ?? 2),
        nextAt: typeof water?.nextAt === "number" ? water.nextAt : null,
      },
      acknowledged,
    };
  } catch {
    return emptyCues();
  }
}

function normalizeReminder(item: Partial<Reminder> | null): Reminder | null {
  if (!item || typeof item.id !== "string" || typeof item.line !== "string") {
    return null;
  }
  if (!Number.isInteger(item.istHour) || !Number.isInteger(item.istMinute)) {
    return null;
  }
  const dated =
    Number.isInteger(item.istYear) && Number.isInteger(item.istMonth) && Number.isInteger(item.istDay);
  const today = istCalendar(new Date());
  return {
    id: item.id,
    line: item.line,
    istYear: dated ? item.istYear! : today.year,
    istMonth: dated ? item.istMonth! : today.month,
    istDay: dated ? item.istDay! : today.day,
    istHour: item.istHour!,
    istMinute: item.istMinute!,
    repeats: item.repeats === true || !dated,
    done: item.done === true,
    snoozeUntil: typeof item.snoozeUntil === "number" ? item.snoozeUntil : null,
  };
}

export function waterIsDue(store: CueStore, now: Date): boolean {
  return store.water.enabled && store.water.nextAt !== null && store.water.nextAt <= now.getTime();
}

export function armWater(water: WaterBreak, now: Date): WaterBreak {
  const hours = clampHours(water.intervalHours);
  if (!water.enabled) {
    return { enabled: false, intervalHours: hours, nextAt: null };
  }
  return { enabled: true, intervalHours: hours, nextAt: now.getTime() + hours * 60 * 60 * 1000 };
}

export function clampHours(value: number): number {
  if (!Number.isFinite(value)) {
    return 2;
  }
  return Math.min(8, Math.max(1, Math.round(value)));
}

export function formatIstStamp(instant: Date): string {
  const formatted = new Intl.DateTimeFormat(undefined, {
    timeZone: "Asia/Kolkata",
    month: "short",
    day: "numeric",
    year: "numeric",
    hour: "numeric",
    minute: "2-digit",
  }).format(instant);
  return `${formatted} IST`;
}

export function formatIstClock(hour: number, minute: number): string {
  const marker = hour >= 12 ? "p.m." : "a.m.";
  const hour12 = hour % 12 === 0 ? 12 : hour % 12;
  return `${hour12}:${String(minute).padStart(2, "0")} ${marker} IST`;
}

export function formatDeviceTime(instant: Date, now: Date): string {
  const time = new Intl.DateTimeFormat(undefined, {
    hour: "numeric",
    minute: "2-digit",
  }).format(instant);
  const sameDay = instant.toDateString() === now.toDateString();
  if (sameDay) {
    return `${time} on this computer`;
  }
  const day = new Intl.DateTimeFormat(undefined, {
    weekday: "short",
    month: "short",
    day: "numeric",
  }).format(instant);
  return `${time} on ${day}, this computer`;
}
