import { expect, test } from "bun:test";

import { fieldsOf, readingLines, withFields } from "../app/domain/brain-schedule";

import type { Schedule } from "../app/domain/brain-schedule";

const stored: Schedule = {
  zone: "Etc/UTC",
  room: 4,
  rules: [{ every: { n: 1, unit: "week", from: "calendar", days: [{ weekdays: ["monday"] }], times: [{ at: "09:00:00" }] }, start: "2027-01-04T09:00:00" }],
  except: [{ dates: ["2027-01-11"] }],
  changes: [{ turn: 1_800_000_000_000 }]
};

const key = (name: string): string => name;

test("a save from the fields keeps every part they do not show", () => {
  const fields = fieldsOf(stored)!;

  expect(withFields(stored, fields)).toEqual(stored);
  expect(withFields(stored, { ...fields, times: "10:30" })).toEqual({
    ...stored,
    rules: [{ ...stored.rules[0]!, every: { ...stored.rules[0]!.every!, times: [{ at: "10:30" }] } }]
  });
});

test("a changed step is counted afresh, and a unit under a day takes no time of day", () => {
  const written = withFields(stored, { ...fieldsOf(stored)!, unit: "hour", n: 2 });

  expect(written.rules[0]!.start).toBeUndefined();
  expect(written.rules[0]!.every).toMatchObject({ n: 2, unit: "hour", days: [], times: [] });
});

test("a schedule the fields would cut takes JSON", () => {
  expect(fieldsOf({ ...stored, rules: [...stored.rules, { at: ["2027-02-01T09:00:00"] }] })).toBeNull();
  expect(fieldsOf({ rules: [{ on: { event: "spoken", each: false, offset: stored.rules[0] as never } }] })).toBeNull();
});

test("a reading is given whole or not at all", () => {
  expect(readingLines(stored, key, "en")).not.toBeNull();
  expect(readingLines({ ...stored, unless: [{ event: "spoken" }] }, key, "en")).toBeNull();
  expect(readingLines({ ...stored, except: [{ months: [1] }] }, key, "en")).toBeNull();
  expect(readingLines({ ...stored, rules: [{ ...stored.rules[0]!, zone: "Asia/Tokyo" }] }, key, "en")).toBeNull();
});
