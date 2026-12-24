// A promise's schedule as the screen says it and edits it (docs/design.md, 「The screen」). The reading is built in
// the screen's language only where the packs cover every part of the schedule; else there is none and the brain's
// English sentence stands, so a reading never leaves a part out.

import type { components } from "bmo-brain-client/schema";

type Schemas = components["schemas"];

export type Schedule = Schemas["Schedule"];
export type Rule = Schemas["Rule"];
export type Unit = Schemas["Unit"];
export type Weekday = Schemas["Weekday"];
type DaySet = Schemas["DaySet"];
type TimeSpec = Schemas["TimeSpec"];
type Span = Schemas["Span"];

export type Words = (key: string, named?: Record<string, string | number>) => string;

export const UNITS: readonly Unit[] = ["minute", "hour", "day", "week", "month", "year"];
export const WEEKDAYS: readonly Weekday[] = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];

export const takesTimes = (unit: Unit): boolean => unit !== "minute" && unit !== "hour";

// Whether nothing but these members of an object holds anything.
function only(value: object, members: readonly string[]): boolean {
  return Object.entries(value).every(
    ([name, held]) => members.includes(name) || held === null || held === undefined || held === false || (Array.isArray(held) && held.length === 0)
  );
}

// --- Moments ---

// A date and time on the schedule's own clocks, written as it stands in no zone of the reader's.
export function wallText(wall: string, locale: string): string {
  return new Intl.DateTimeFormat(locale, { dateStyle: "medium", timeStyle: "short", timeZone: "UTC" }).format(new Date(`${wall.slice(0, 16)}Z`));
}

export function momentText(at: number, zone: string | undefined, locale: string): string {
  return new Intl.DateTimeFormat(locale, { weekday: "short", year: "numeric", month: "numeric", day: "numeric", hour: "2-digit", minute: "2-digit", timeZone: zone }).format(at);
}

// The wall time of a turn as the brain shows it, `Fri 2027-01-02 09:00 +09:00`, as a date-time field takes it.
export function wallOfShown(shown: string): string {
  const [, day, time] = shown.split(" ");

  return `${day}T${time}`;
}

const dateText = (date: string, locale: string): string =>
  new Intl.DateTimeFormat(locale, { dateStyle: "medium", timeZone: "UTC" }).format(new Date(`${date}T00:00Z`));

export function weekdayName(day: Weekday, locale: string): string {
  return new Intl.DateTimeFormat(locale, { weekday: "long", timeZone: "UTC" }).format(Date.UTC(2024, 0, 1 + WEEKDAYS.indexOf(day)));
}

const monthDayName = (month: number, day: number, locale: string): string =>
  new Intl.DateTimeFormat(locale, { month: "long", day: "numeric", timeZone: "UTC" }).format(Date.UTC(2024, month - 1, day));

const listed = (parts: readonly string[]): string => parts.join(", ");

// --- The reading ---

interface Reading {
  t: Words;
  locale: string;
}

function spanWords({ t }: Reading, span: Span): string | null {
  const parts = (["years", "months", "weeks", "days", "hours", "minutes"] as const).filter((unit) => (span[unit] ?? 0) !== 0);

  if (parts.length === 0 || parts.some((unit) => span[unit] < 0)) return null;

  return parts.map((unit) => t(`brain.schedule.read.span.${unit}`, { n: span[unit] })).join(" ");
}

const DAY_MEMBERS = ["weekdays", "kinds", "holiday", "monthDays", "nth", "yearDays", "dates"] as const;

function dayWords({ t, locale }: Reading, set: DaySet): string | null {
  const members = DAY_MEMBERS.filter((name) => (name === "holiday" ? Array.isArray(set.holiday) : (set[name]?.length ?? 0) > 0));

  // A set of two members takes the days that meet both, which the packs do not say.
  if (members.length !== 1 || !only(set, members)) return null;

  switch (members[0]!) {
    case "weekdays":
      return listed(set.weekdays!.map((day) => weekdayName(day, locale)));
    case "kinds":
      return listed(set.kinds!.map((kind) => t(`brain.schedule.read.kind.${kind}`)));
    case "holiday":
      return set.holiday!.length === 0 ? t("brain.schedule.read.holiday") : null;
    case "monthDays":
      return listed(
        set.monthDays!.map((day) => {
          if (day > 0) return t("brain.schedule.read.month_day", { n: day });

          return day === -1 ? t("brain.schedule.read.month_last") : t("brain.schedule.read.month_from_end", { n: -day });
        })
      );
    case "nth":
      if (set.nth!.some((nth) => nth.n < -1)) return null;

      return listed(
        set.nth!.map((nth) => {
          const of = nth.of === "weekday" || nth.of === "workday" ? t(`brain.schedule.read.kind.${nth.of}`) : weekdayName(nth.of, locale);

          return nth.n === -1 ? t("brain.schedule.read.nth_last", { of }) : t("brain.schedule.read.nth", { n: nth.n, of });
        })
      );
    case "yearDays":
      return listed(set.yearDays!.map((day) => monthDayName(day.month, day.day, locale)));
    case "dates":
      return listed(set.dates!.map((date) => dateText(date, locale)));
  }
}

function daysWords(reading: Reading, sets: readonly DaySet[]): string | null {
  const said = sets.map((set) => dayWords(reading, set));

  return said.includes(null) ? null : listed(said as string[]);
}

const clock = (time: string): string => time.slice(0, 5);

function timeWords({ t }: Reading, spec: TimeSpec): string {
  if ("at" in spec) return clock(spec.at);
  if ("each" in spec) return t("brain.schedule.read.each", { from: clock(spec.each.from), to: clock(spec.each.to), n: spec.each.minutes });
  if ("any" in spec) return t("brain.schedule.read.any", { from: clock(spec.any.from), to: clock(spec.any.to) });

  const sun = t(`brain.schedule.read.sun.${spec.sun.event}`);
  const offset = spec.sun.offset;

  if (offset === 0) return sun;

  return t(offset > 0 ? "brain.schedule.read.sun_after" : "brain.schedule.read.sun_before", { sun, n: Math.abs(offset) });
}

// The day a rule without days takes is the one it starts on, said so that it can be corrected.
function startDay({ t, locale }: Reading, unit: Unit, start: string): string | null {
  const date = new Date(`${start.slice(0, 10)}T00:00Z`);

  if (unit === "week") return new Intl.DateTimeFormat(locale, { weekday: "long", timeZone: "UTC" }).format(date);
  if (unit === "month") return t("brain.schedule.read.month_day", { n: date.getUTCDate() });
  if (unit === "year") return monthDayName(date.getUTCMonth() + 1, date.getUTCDate(), locale);

  return null;
}

function everyWords(reading: Reading, rule: Rule): string[] | null {
  const { t, locale } = reading;
  const every = rule.every!;

  if (!only(every, ["n", "unit", "from", "days", "times"])) return null;

  const parts = [every.n === 1 ? t(`brain.schedule.read.every.${every.unit}`) : t(`brain.schedule.read.every_n.${every.unit}`, { n: every.n })];
  const chained = every.from === "done";

  if (chained) parts.push(t("brain.schedule.read.from_done"));

  if (every.days?.length) {
    const days = daysWords(reading, every.days);

    if (days === null) return null;

    parts.push(days);
  } else if (!chained && rule.start) {
    const day = startDay(reading, every.unit, rule.start);

    if (day !== null) parts.push(day);
  }

  if (every.times?.length) parts.push(listed(every.times.map((spec) => timeWords(reading, spec))));
  else if (!chained && rule.start && takesTimes(every.unit)) parts.push(rule.start.slice(11, 16));

  const lines = [parts.join(" · ")];

  if (rule.start) lines.push(t("brain.schedule.read.start", { at: wallText(rule.start, locale) }));

  return lines;
}

function ruleWords(reading: Reading, rule: Rule): string[] | null {
  const { t, locale } = reading;

  if (!only(rule, ["at", "every", "start", "until", "count"])) return null;

  let lines: string[] | null = null;

  if (rule.every) lines = everyWords(reading, rule);
  else if (rule.at) lines = [t("brain.schedule.read.at", { at: listed(rule.at.map((at) => wallText(at, locale))) })];

  if (lines === null) return null;
  if (rule.until) lines.push(t("brain.schedule.read.until", { at: wallText(rule.until, locale) }));
  if (rule.count) lines.push(t("brain.schedule.read.count", { n: rule.count }));

  return lines;
}

// Whether the schedule asks which days are public holidays, as the brain's own reading tells them.
function readsHolidays(schedule: Schedule): boolean {
  const days = [...schedule.rules.flatMap((rule) => rule.every?.days ?? []), ...(schedule.except ?? [])];

  return (
    Boolean(schedule.shift) ||
    days.some((set) => Array.isArray(set.holiday) || set.kinds?.some((kind) => kind === "workday" || kind === "off") || set.nth?.some((nth) => nth.of === "workday"))
  );
}

const SAID = ["zone", "country", "room", "person", "rules", "also", "except", "shift", "changes", "again", "condition", "paused"];

/** The schedule in the screen's words, a line each, or none where the packs do not cover all of it. */
export function readingLines(schedule: Schedule, t: Words, locale: string): string[] | null {
  const reading: Reading = { t, locale };

  if (!only(schedule, SAID)) return null;

  const lines: string[] = [];

  for (const [place, rule] of schedule.rules.entries()) {
    const said = ruleWords(reading, rule);

    if (said === null) return null;
    if (place > 0) lines.push(t("brain.schedule.read.and"));

    lines.push(...said);
  }

  if (schedule.also?.length) lines.push(t("brain.schedule.read.also", { at: listed(schedule.also.map((at) => wallText(at, locale))) }));

  if (schedule.except?.length) {
    const days = daysWords(reading, schedule.except);

    if (days === null) return null;

    lines.push(t("brain.schedule.read.except", { days }));
  }

  if (schedule.shift) lines.push(t(`brain.schedule.read.shift.${schedule.shift}`));

  for (const change of schedule.changes ?? []) {
    const turn = momentText(change.turn, schedule.zone ?? undefined, locale);

    lines.push(change.to ? t("brain.schedule.read.moved", { turn, to: wallText(change.to, locale) }) : t("brain.schedule.read.skipped", { turn }));
  }

  if (schedule.again) {
    const every = spanWords(reading, schedule.again.every);

    if (every === null || schedule.again.until) return null;

    lines.push(t("brain.schedule.read.again", { every, n: schedule.again.times }));
  }

  if (schedule.condition) lines.push(t("brain.schedule.read.condition", { words: schedule.condition }));

  if (schedule.paused) {
    const until = schedule.paused.until;

    lines.push(until ? t("brain.schedule.read.paused_until", { at: wallText(until, locale) }) : t("brain.schedule.read.paused"));
  }

  if (typeof schedule.room === "number") lines.push(t("brain.schedule.read.room", { n: schedule.room }));
  else if (schedule.room === "private") lines.push(schedule.person ? t("brain.schedule.read.private_of", { person: schedule.person }) : t("brain.schedule.read.private"));

  if (schedule.zone) lines.push(t("brain.schedule.read.zone", { zone: schedule.zone }));
  if (schedule.country && readsHolidays(schedule)) lines.push(t("brain.schedule.read.country", { country: schedule.country }));

  return lines;
}

// --- The form ---

// The shapes the form edits by fields: one rule of one time or of steps. Everything else of the schedule stands as
// it was through a save.
export interface Fields {
  kind: "at" | "every";
  at: string;
  n: number;
  unit: Unit;
  from: Schemas["CountFrom"];
  weekdays: Weekday[];
  times: string;
  until: string;
  count: string;
  condition: string;
}

const toMinutes = (wall: string | null | undefined): string => (wall ?? "").slice(0, 16);

// The weekdays a rule's days are, where they are nothing else.
function weekdaysOf(days: readonly DaySet[]): Weekday[] | null {
  if (days.length === 0) return [];

  const [set] = days;

  return days.length === 1 && only(set!, ["weekdays"]) ? [...(set!.weekdays ?? [])] : null;
}

/** The fields a schedule opens in, or none where it takes JSON. */
export function fieldsOf(schedule: Schedule): Fields | null {
  const [rule, ...rest] = schedule.rules;

  if (rule === undefined || rest.length > 0 || !only(rule, ["at", "every", "start", "until", "count"])) return null;

  const shared = { until: toMinutes(rule.until), count: String(rule.count ?? ""), condition: schedule.condition ?? "" };

  if (rule.at) {
    return rule.at.length === 1 ? { kind: "at", at: toMinutes(rule.at[0]), n: 1, unit: "day", from: "calendar", weekdays: [], times: "", ...shared } : null;
  }

  const every = rule.every;

  if (!every) return null;

  const times = every.times ?? [];
  const weekdays = weekdaysOf(every.days ?? []);

  if (weekdays === null || (weekdays.length > 0 && every.unit !== "week") || !times.every((spec) => "at" in spec)) return null;

  return {
    kind: "every",
    at: "",
    n: every.n,
    unit: every.unit,
    from: every.from,
    weekdays,
    times: times.map((spec) => clock((spec as { at: string }).at)).join(", "),
    ...shared
  };
}

/** The schedule with what the fields changed of it, every part they do not show as it was. */
export function withFields(schedule: Schedule, fields: Fields): Schedule {
  const opened = fieldsOf(schedule)!;
  const changed = (name: keyof Fields): boolean => JSON.stringify(opened[name]) !== JSON.stringify(fields[name]);
  const rule: Rule = { ...schedule.rules[0]! };

  if (fields.kind === "at") {
    if (changed("at")) rule.at = [fields.at];
  } else {
    const every = { ...rule.every!, n: fields.n, unit: fields.unit, from: fields.from };

    if (changed("weekdays") || changed("unit")) every.days = fields.unit === "week" && fields.weekdays.length > 0 ? [{ weekdays: fields.weekdays }] : [];

    if (!takesTimes(fields.unit)) every.times = [];
    else if (changed("times")) {
      every.times = fields.times
        .split(",")
        .map((time) => time.trim())
        .filter(Boolean)
        .map((at) => ({ at }));
    }

    rule.every = every;

    // The brain counts a changed step from the moment it is written, not from where the old one started.
    if (changed("n") || changed("unit") || changed("from") || changed("weekdays")) delete rule.start;
  }

  if (changed("until")) rule.until = fields.until || null;
  if (changed("count")) rule.count = fields.count === "" ? null : Number(fields.count);

  const written: Schedule = { ...schedule, rules: [rule] };

  if (changed("condition")) written.condition = fields.condition.trim() || null;

  return written;
}
