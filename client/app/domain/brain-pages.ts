import { computed, ref, shallowRef } from "vue";

// A list the screen reads a page at a time (docs/design.md, 「The screen」): what stands read, whether more stands past
// it, whether a read is on its way, and the cursor the next page starts after. A read a newer first page overtook, or
// one on its way when the list was cleared, is dropped, so an older answer is never drawn over a newer one.

// The most a route answers in one page.
const MOST = 500;

export interface PageOf<T> {
  items: T[];
  more: boolean;
}

export interface PagedOptions<T, Q, C> {
  // Reads one page of what `query` asks, past the member `after` names.
  read: (query: Q, after: C | null, limit: number) => Promise<PageOf<T>>;
  cursor: (item: T) => C;
  size: number;
  // What a first page shows of what it read.
  shown?: (items: T[]) => T[];
  // What stands once a next page's members join those held.
  merge?: (held: T[], added: T[]) => T[];
}

export function pagedList<T, Q, C>(options: PagedOptions<T, Q, C>) {
  // Null until a first page has landed.
  const items = shallowRef<T[] | null>(null);
  const more = ref(false);
  // Whether the newest first read landed; a failed one keeps the members held.
  const loaded = ref(false);
  const reading = ref(false);
  const adding = ref(false);
  const busy = computed(() => reading.value || adding.value);
  // What the members held were read under, which the next pages are read under too.
  const query = shallowRef<Q | null>(null);
  let cursor: C | null = null;
  // Bumped by a first read and by clearing, and again as a first page lands.
  let turn = 0;
  let landed = 0;

  // The first page, or as many members as `wanted` where a list is read again. `then` runs while the list still reads
  // as busy, and is told whether the read is still the newest.
  async function first(asked: Q, wanted = options.size, then?: (page: T[], current: () => boolean) => Promise<void>): Promise<void> {
    const mine = ++turn;
    const current = (): boolean => mine === turn;

    reading.value = true;
    adding.value = false;

    try {
      const page = await options.read(asked, null, Math.min(MOST, Math.max(options.size, wanted)));

      if (!current()) return;

      landed++;
      items.value = options.shown?.(page.items) ?? page.items;
      more.value = page.more;
      cursor = page.items.length === 0 ? null : options.cursor(page.items[page.items.length - 1]!);
      query.value = asked;
      loaded.value = true;
      await then?.(page.items, current);
    } catch (error) {
      if (!current()) return;

      loaded.value = false;
      throw error;
    } finally {
      if (current()) reading.value = false;
    }
  }

  // One page more. It answers false while a first page is on its way, and throws where the page failed, keeping what
  // was read so the same page is asked again.
  async function next(then?: (page: T[]) => Promise<void>): Promise<boolean> {
    const asked = query.value;

    if (reading.value || asked === null) return false;

    const mine = turn;
    const under = landed;
    const current = (): boolean => mine === turn && under === landed;

    adding.value = true;

    try {
      const page = await options.read(asked, cursor, options.size);

      if (!current()) return true;

      const held = items.value ?? [];

      items.value = options.merge?.(held, page.items) ?? [...held, ...page.items];
      more.value = page.more;
      if (page.items.length > 0) cursor = options.cursor(page.items[page.items.length - 1]!);
      await then?.(page.items);
    } finally {
      if (current()) adding.value = false;
    }

    return true;
  }

  function clear(): void {
    turn++;
    items.value = null;
    more.value = false;
    loaded.value = false;
    reading.value = false;
    adding.value = false;
    query.value = null;
    cursor = null;
  }

  return { items, more, loaded, busy, query, first, next, clear };
}
