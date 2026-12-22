import { expect, test } from "bun:test";

import { pagedList } from "../app/domain/brain-pages";

// The paging every list of the screen reads through.

interface Asked {
  query: string;
  after: number | null;
  limit: number;
}

interface Item {
  id: number;
}

function source(total: number) {
  const asked: Asked[] = [];
  const failing = { next: false };
  const list = pagedList<Item, string, number>({
    size: 50,
    cursor: (item) => item.id,
    read: async (query, after, limit) => {
      asked.push({ query, after, limit });

      if (failing.next) {
        failing.next = false;
        throw new Error("unavailable");
      }

      const from = after ?? 0;
      const count = Math.min(limit, total - from);

      return { items: Array.from({ length: count }, (_, n) => ({ id: from + n + 1 })), more: from + count < total };
    }
  });

  return { list, asked, failing };
}

const ids = (items: Item[] | null) => (items ?? []).map((item) => item.id);
const upTo = (last: number) => Array.from({ length: last }, (_, n) => n + 1);

test("a first page of fifty, then the next after its last member under the same words, none twice", async () => {
  const { list, asked } = source(70);

  await list.first("tea");
  expect(ids(list.items.value)).toEqual(upTo(50));
  expect(list.more.value).toBe(true);

  await list.next();
  expect(asked).toEqual([
    { query: "tea", after: null, limit: 50 },
    { query: "tea", after: 50, limit: 50 }
  ]);
  expect(ids(list.items.value)).toEqual(upTo(70));
  expect(list.more.value).toBe(false);
});

test("a page that fails keeps what was read and is read again", async () => {
  const { list, asked, failing } = source(70);

  await list.first("");
  failing.next = true;
  await expect(list.next()).rejects.toThrow("unavailable");
  expect(ids(list.items.value)).toEqual(upTo(50));

  await list.next();
  expect(asked.map((one) => one.after)).toEqual([null, 50, 50]);
  expect(ids(list.items.value)).toEqual(upTo(70));
});

test("an older answer that comes late is not drawn over the newer list, and no next page is read meanwhile", async () => {
  const answers = new Map<string, (items: Item[]) => void>();
  const list = pagedList<Item, string, number>({
    size: 50,
    cursor: (item) => item.id,
    read: (query) => new Promise((done) => answers.set(query, (items) => done({ items, more: false })))
  });

  const older = list.first("old");
  const newer = list.first("new");

  expect(await list.next()).toBe(false);
  answers.get("new")!([{ id: 2 }]);
  await newer;
  answers.get("old")!([{ id: 1 }]);
  await older;
  expect(ids(list.items.value)).toEqual([2]);
  expect(list.busy.value).toBe(false);
});
