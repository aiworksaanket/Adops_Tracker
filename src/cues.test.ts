import assert from "node:assert/strict";
import {
  armWater,
  cueToOpen,
  dueReminders,
  emptyCues,
  reminderKey,
  formatDeviceTime,
  istWallToInstant,
  reminderInstant,
  reminderIsAhead,
  waterIsDue,
} from "./cues.ts";

const morning = {
  id: "one",
  line: "Send the pacing note",
  istYear: 2026,
  istMonth: 11,
  istDay: 20,
  istHour: 9,
  istMinute: 30,
  repeats: true,
  done: false,
  snoozeUntil: null,
};

const now = new Date("2026-11-20T05:00:00.000Z");
const instant = reminderInstant(morning, now);
assert.equal(instant.toISOString(), "2026-11-20T04:00:00.000Z");

const toronto = new Intl.DateTimeFormat("en-US", {
  timeZone: "America/Toronto",
  hour: "2-digit",
  minute: "2-digit",
  hourCycle: "h23",
  day: "2-digit",
}).formatToParts(instant);
const part = (type: string) => toronto.find((item) => item.type === type)?.value;
assert.equal(part("day"), "19");
assert.equal(part("hour"), "23");
assert.equal(part("minute"), "00");

const before = new Date("2026-11-20T03:00:00.000Z");
const store = emptyCues();
store.reminders = [morning];
assert.equal(dueReminders(store, before).length, 0);
assert.equal(dueReminders(store, now).length, 1);
store.acknowledged.one = "2026-11-20";
assert.equal(dueReminders(store, now).length, 0);

const once = {
  ...morning,
  id: "two",
  repeats: false,
  line: "Update Tier 1 Pacing Report",
};
const later = { ...store, reminders: [once], acknowledged: {} };
assert.equal(dueReminders(later, now).length, 1);
once.snoozeUntil = now.getTime() + 10 * 60 * 1000;
assert.equal(dueReminders(later, now).length, 0);
once.snoozeUntil = null;
once.done = true;
assert.equal(dueReminders(later, now).length, 0);

const future = {
  ...morning,
  id: "later",
  repeats: false,
  istHour: 18,
  istMinute: 0,
  done: false,
  snoozeUntil: null,
};
assert.equal(reminderIsAhead(future, now), true);
assert.equal(dueReminders({ ...store, reminders: [future], acknowledged: {} }, now).length, 0);
assert.equal(reminderIsAhead(once, now), false);

const water = armWater({ enabled: true, intervalHours: 2, nextAt: null }, now);
assert.equal(water.nextAt, now.getTime() + 2 * 60 * 60 * 1000);
assert.equal(waterIsDue({ ...store, water }, now), false);
assert.equal(waterIsDue({ ...store, water: { ...water, nextAt: now.getTime() } }, now), true);

const closed = emptyCues();
closed.reminders = [{ ...morning, repeats: false }];
closed.water = { enabled: true, intervalHours: 2, nextAt: now.getTime() };
const parked = new Set([reminderKey(closed.reminders[0])]);
assert.equal(cueToOpen(closed, now, parked)?.kind, "water");
assert.equal(cueToOpen(closed, now, new Set())?.kind, "reminder");

const local = formatDeviceTime(istWallToInstant({ year: 2026, month: 11, day: 20 }, 9, 30), now);
assert.match(local, /computer/);

console.log("cues ok");
