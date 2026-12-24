import { afterAll, beforeAll, beforeEach, describe, expect, test } from "bun:test";
import { spawn } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";

import { chromium } from "playwright-core";

import type { ChildProcess } from "node:child_process";
import type { Browser, Locator, Page, Route } from "playwright-core";

// The brain's screen (docs/design.md, 「The screen」) driven in a real Chromium, at a wide window, for what writes,
// deletes or guards a row. The pointer's carries, with the mouse: a piece of the layer view carried to another place,
// a layer carried among the layers, and a piece dropped on another layer, on the unfiled or on its own layer. An org
// brain, read and never written. A row a service left, and a fixed row: no edit, no end and no carry that would
// write it. The screen stands alone on the host under `host/`, and the brain's routes are answered by a stand-in
// holding an agent's brain, which keeps every write, so what the screen wrote is read back and the screen read again
// shows it, and the base beside it. A promise's schedule changed on its memory. Skipped where the browser playwright-core pins is not on the machine.

function browserReady(): boolean {
  try {
    return existsSync(chromium.executablePath());
  } catch {
    return false;
  }
}

const ready = browserReady();
const CLIENT = new URL("../..", import.meta.url).pathname;
const HOST = new URL("./host", import.meta.url).pathname;
const RELAY = "/relay/brain";
const WORDS = JSON.parse(readFileSync(new URL("../../i18n/locales/ko.json", import.meta.url), "utf8")) as {
  brain: {
    title: Record<string, string>;
    action: Record<string, string>;
    hint: Record<string, string>;
    error: Record<string, string>;
    field: Record<string, string>;
    judgement: Record<string, string>;
    schedule: { field: Record<string, string> };
  };
};

// --- The stand-in brain ---

interface Row {
  id: number;
  type: string;
  text: string;
  layerId: number | null;
  position: number;
  status: "active" | "pending" | "superseded";
  // The key of the service that left the row, where a holder left it (the brain's `docs/design.md`,
  // 「What a holder leaves」).
  heldBy?: string;
  fixed?: boolean;
  schedule?: Record<string, unknown>;
}

interface LayerRow {
  id: number;
  name: string;
  position: number;
}

interface Write {
  method: string;
  path: string;
  body: Record<string, unknown>;
}

interface Read {
  path: string;
  query: URLSearchParams;
}

const AT = 1_790_000_000_000;
let layers: LayerRow[] = [];
let rows: Row[] = [];
let writes: Write[] = [];
let reads: Read[] = [];

// The base, brain 2, an org brain the screen reads and never writes (docs/design.md, 「The screen」): one layer and one
// memory in it.
const ORG_TEXT = "Read the whole log before retrying a failed step.";

function orgMemory(): Record<string, unknown> {
  return { ...memoryOf({ id: 201, type: "tip", text: ORG_TEXT, layerId: 21, position: 1, status: "active" }), brainId: 2 };
}

function seed(): void {
  layers = [
    { id: 1, name: "persona-core", position: 1 },
    { id: 2, name: "lore", position: 2 },
    { id: 3, name: "notes", position: 3 }
  ];
  rows = [
    { id: 1, type: "persona", text: "persona one", layerId: 1, position: 1, status: "active" },
    { id: 2, type: "persona", text: "persona two", layerId: 1, position: 2, status: "active" },
    { id: 3, type: "fact", text: "lore one", layerId: 2, position: 1, status: "active" },
    { id: 4, type: "fact", text: "lore two", layerId: 2, position: 2, status: "active" },
    { id: 5, type: "fact", text: "lore three", layerId: 2, position: 3, status: "active" },
    { id: 6, type: "fact", text: "lore four", layerId: 2, position: 4, status: "active" },
    { id: 7, type: "fact", text: "note one", layerId: 3, position: 1, status: "active" },
    { id: 8, type: "fact", text: "unfiled one", layerId: null, position: 0, status: "active" }
  ];
  writes = [];
  reads = [];
  keptFrom = null;
  fixedElsewhere = null;
}

function memoryOf(row: Row): Record<string, unknown> {
  return {
    ...row,
    brainId: 1,
    actorName: "writer-a",
    consolidatedAt: null,
    createdAt: AT,
    fixed: row.fixed ?? false,
    importance: 5,
    key: null,
    labels: {},
    lastConfirmedAt: null,
    lastUsedAt: null,
    lineageId: row.id,
    reason: null,
    recallCondition: null,
    releaseCondition: null,
    subjects: [],
    supersededAt: null,
    supersededBy: null,
    supersedes: [],
    useCount: 0,
    validFrom: AT,
    validTo: null
  };
}

function layerOf(layer: LayerRow): Record<string, unknown> {
  return { ...layer, brainId: 1, createdAt: AT, description: "" };
}

const byPosition = <T extends { id: number; position: number }>(a: T, b: T) => a.position - b.position || a.id - b.id;

function listed(query: URLSearchParams): Row[] {
  const statuses = query.get("status")?.split(",");
  const types = query.get("type")?.split(",");
  const layerId = query.get("layerId");

  return rows
    .filter((row) => (statuses === undefined ? row.status === "active" : statuses.includes(row.status)))
    .filter((row) => types === undefined || types.includes(row.type))
    .filter((row) => (layerId !== null ? row.layerId === Number(layerId) : query.get("unfiled") !== "true" || row.layerId === null))
    .sort(byPosition);
}

// A version as the brain writes it: the old row superseded, the new one at the layer and position given, the old
// ones where none is, and after the last of the layer it moves into where it moves and names no position.
function versioned(id: number, body: Record<string, unknown>): Row {
  const old = rows.find((row) => row.id === id && row.status === "active")!;
  const layerId = "layerId" in body ? (body.layerId as number | null) : old.layerId;
  const last = Math.max(-1, ...rows.filter((row) => row.layerId === layerId).map((row) => row.position));
  const position = typeof body.position === "number" ? body.position : layerId === old.layerId ? old.position : last + 1;
  const schedule = "schedule" in body ? (body.schedule as Row["schedule"]) : old.schedule;
  const row: Row = { ...old, id: Math.max(...rows.map((one) => one.id)) + 1, layerId, position, schedule };

  old.status = "superseded";
  rows.push(row);

  return row;
}

function reading(): Record<string, unknown> {
  return { words: "Every day.", turns: [{ at: AT, shown: "Mon 2027-01-04 09:00 +00:00", turn: AT, unconfirmed: false }], then: "more" };
}

function json(route: Route, body: unknown): Promise<void> {
  return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(body) });
}

// The row the stand-in keeps from a writer, kept as a row a service left is kept: the write is refused with the
// brain's conflict, its sentence naming the holder, and from that moment the row answers `heldBy`, as a row does
// once its holder has declared it (docs/design.md, 「What a holder leaves」).
let keptFrom: number | null = null;

function refusal(route: Route, id: number): Promise<void> {
  rows.find((row) => row.id === id)!.heldBy = "application-a";

  return route.fulfill({
    status: 409,
    contentType: "application/json",
    body: JSON.stringify({
      code: "conflict",
      error: `Memory ${id} is held by "application-a", which move may neither change nor close.`
    })
  });
}

// The row another writer fixes while the screen still shows it unfixed: its move is refused as the brain refuses a
// fixed row's, and it answers `fixed` from then on.
let fixedElsewhere: number | null = null;

async function answer(route: Route): Promise<void> {
  const request = route.request();
  const url = new URL(request.url());
  const path = url.pathname.slice(RELAY.length);
  const method = request.method();

  if (method === "GET") reads.push({ path, query: url.searchParams });

  if (method !== "GET") {
    const body = (request.postDataJSON() ?? {}) as Record<string, unknown>;

    writes.push({ method, path, body });

    const version = /^\/brains\/1\/memories\/(\d+)\/versions$/.exec(path);
    const layer = /^\/brains\/1\/layers\/(\d+)$/.exec(path);

    if (method === "POST" && version !== null) {
      const id = Number(version[1]);

      if (id === keptFrom) return refusal(route, id);

      return json(route, memoryOf(versioned(id, body)));
    }

    const moved = /^\/brains\/1\/memories\/(\d+)$/.exec(path);

    if (method === "PATCH" && moved !== null && Number(moved[1]) === keptFrom) return refusal(route, Number(moved[1]));

    if (method === "PATCH" && moved !== null && Number(moved[1]) === fixedElsewhere) {
      rows.find((row) => row.id === fixedElsewhere)!.fixed = true;

      return route.fulfill({
        status: 409,
        contentType: "application/json",
        body: JSON.stringify({ code: "conflict", error: `Memory ${fixedElsewhere} is fixed.` })
      });
    }

    const fix = /^\/brains\/1\/memories\/(\d+)\/fixed$/.exec(path);

    if ((method === "PUT" || method === "DELETE") && fix !== null) {
      const row = rows.find((one) => one.id === Number(fix[1]))!;

      row.fixed = method === "PUT";

      return json(route, memoryOf(row));
    }

    if (method === "POST" && path === "/schedule-previews") return json(route, reading());

    if (method === "POST" && path === "/brains/1/similar") return json(route, { memories: rows.filter((row) => row.fixed).map(memoryOf), nodes: [] });

    if (method === "PATCH" && layer !== null) {
      const changed = layers.find((one) => one.id === Number(layer[1]))!;

      changed.position = typeof body.position === "number" ? body.position : changed.position;

      return json(route, layerOf(changed));
    }

    return route.fulfill({ status: 404 });
  }

  const promise = /^\/brains\/1\/memories\/(\d+)\/schedule$/.exec(path);

  if (promise !== null) {
    const row = rows.find((one) => one.id === Number(promise[1]))!;

    return json(route, { memoryId: row.id, lineageId: row.id, schedule: row.schedule, nextAt: AT, standing: "due", reading: reading(), tellings: [] });
  }

  // One row of this brain and its lineage, as the row view reads them, under whatever id a test seeds.
  const one = /^\/brains\/1\/(memories|lineages)\/(\d+)$/.exec(path);

  if (one !== null) {
    const found = rows.find((row) => row.id === Number(one[2]));

    if (found === undefined) return route.fulfill({ status: 404 });

    return json(route, one[1] === "lineages" ? [memoryOf(found)] : memoryOf(found));
  }

  switch (path) {
    case "/events":
      // A stream that names an hour to wait before it is opened again, so the page holds no stream and reads afresh
      // only when the test loads it.
      return route.fulfill({ status: 200, contentType: "text/event-stream", body: "retry: 3600000\n\n" });
    case "/brains":
      return json(route, {
        items: [
          { id: 1, kind: "agent", accountKey: "account-a", agentKey: "writer-a", name: "brain-a", createdAt: AT },
          { id: 2, kind: "org", accountKey: "platform", agentKey: "platform", name: "base", createdAt: AT }
        ],
        more: false
      });
    case "/brains/2/layers":
      return json(route, { items: [{ ...layerOf({ id: 21, name: "rules", position: 1 }), brainId: 2 }], more: false });
    case "/brains/2/subjects":
      return json(route, { items: [], more: false });
    case "/brains/2/types":
      return json(route, { items: [{ type: "tip", reserved: false, count: 1 }], more: false });
    case "/brains/2/tallies":
      return json(route, []);
    case "/brains/2/memories":
      return json(route, { items: [orgMemory()], more: false });
    case "/brains/2/memories/201":
      return json(route, orgMemory());
    case "/brains/2/lineages/201":
      return json(route, [orgMemory()]);
    case "/brains/1/layers":
      return json(route, { items: [...layers].sort(byPosition).map(layerOf), more: false });
    case "/brains/1/subjects":
    case "/brains/1/types":
      return json(route, { items: [], more: false });
    case "/brains/1/tallies":
      return json(route, []);
    case "/brains/1/memories":
      return json(route, { items: listed(url.searchParams).map(memoryOf), more: false });
    case "/brains/1/schedules":
      return json(route, {
        items: rows
          .filter((row) => row.schedule !== undefined && row.status === "active")
          .map((row) => ({ memoryId: row.id, lineageId: row.id, text: row.text, schedule: row.schedule, nextAt: AT, standing: "due" })),
        more: false
      });
    case "/brains/1/persona":
      return route.fulfill({ status: 200, contentType: "text/plain", body: listed(new URLSearchParams("type=persona&layerId=1")).map((row) => row.text).join("\n\n") });
    default:
      return route.fulfill({ status: 404 });
  }
}

// --- The host and the browser ---

const WIDE = { width: 1400, height: 900 };

let host: ChildProcess | null = null;
let origin = "";
let browser: Browser;
let page: Page;

function freePort(): number {
  const server = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch: () => new Response() });
  const port = server.port!;

  void server.stop(true);

  return port;
}

async function until(holds: () => boolean | Promise<boolean>, what: string, ms = 15_000): Promise<void> {
  const end = Date.now() + ms;

  while (!(await holds())) {
    if (Date.now() > end) throw new Error(`${what} did not come within ${ms} ms`);

    await Bun.sleep(25);
  }
}

async function answers(address: string): Promise<boolean> {
  try {
    return (await fetch(address)).ok;
  } catch {
    return false;
  }
}

async function open(place: string): Promise<void> {
  await page.goto(`${origin}/brain/1/book${place}`, { waitUntil: "load" });
  await page.waitForSelector("[data-piece]");
  await page.waitForSelector("[data-layer]");
  // The index's items unfold as its first page lands; a pointer taken to a row mid-unfold lands on another.
  await page.locator("[data-index-scroller]").evaluate((element) =>
    Promise.all(element.getAnimations({ subtree: true }).map((animation) => animation.finished.catch(() => undefined)))
  );
}

const piece = (text: string) => page.locator("[data-piece]", { hasText: text });
const layerRow = (name: string) => page.locator("[data-layer]", { hasText: name });
const shown = () => page.locator("[data-piece] button").allInnerTexts().then((texts) => texts.filter((text) => text !== ""));
const layerNames = () => page.locator("[data-layer] .truncate.font-medium").allInnerTexts();

// The line each row shows: over it where a carried thing would land before it, under it where after it.
async function lines(selector: string): Promise<string[]> {
  return page.locator(selector).evaluateAll((found) =>
    found.map((row) => {
      const shadow = getComputedStyle(row).boxShadow;

      return shadow.includes("0px 2px 0px 0px inset") ? "before" : shadow.includes("0px -2px 0px 0px inset") ? "after" : "";
    })
  );
}

// The lines once the pointer's last move has been taken: the browser hands the page a drag's moves as it gets to
// them, so a line is read again until it shows what is expected, or the time is up and the last reading stands.
async function settledLines(selector: string, expected: string[]): Promise<string[]> {
  let read: string[] = [];

  await until(async () => {
    read = await lines(selector);

    return JSON.stringify(read) === JSON.stringify(expected);
  }, "the line", 2_000).catch(() => undefined);

  return read;
}

// Whether a row stands highlighted as the place a carried piece would go: the ring drawn about it.
async function ringed(row: Locator): Promise<boolean> {
  return row.evaluate((element) => getComputedStyle(element).boxShadow.includes("0px 0px 0px 1px inset"));
}

/** The mouse pressed on a row and moved off the press, so the browser starts carrying it. */
async function pick(row: Locator): Promise<void> {
  const box = (await row.boundingBox())!;

  await page.mouse.move(box.x + 40, box.y + box.height / 2);
  await page.mouse.down();
  await page.mouse.move(box.x + 40, box.y + box.height / 2 - 6, { steps: 3 });
}

/**
 * The carried thing brought over a row: its upper edge, where it lands before the row, or its middle. A browser
 * hands the page a drag over on some moves and not others, and on its own clock while the pointer rests, which a
 * driven pointer does not keep; so the pointer ends on a few moves where it rests, and the page takes one there.
 */
async function bring(row: Locator, at: "upper" | "middle"): Promise<void> {
  const box = (await row.boundingBox())!;
  const y = at === "upper" ? box.y + 4 : box.y + box.height / 2;

  await page.mouse.move(box.x + 40, y, { steps: 8 });

  for (const x of [41, 40, 41, 40]) await page.mouse.move(box.x + x, y);
}

describe.skipIf(!ready)("the brain's screen in a browser", () => {
  beforeAll(async () => {
    const port = freePort();

    origin = `http://127.0.0.1:${port}`;
    // Run by Bun itself, in a process group of its own, so the host and everything it starts go down together; what
    // it says is kept for the message of a start that fails. A shell stands at the group's head and ends the whole
    // group once its input closes, which it does the moment this run ends however it ends, so a run killed from
    // outside leaves no host behind. Nuxt's dev server locks its build folder, and a host an older run left alive
    // still holds that lock while it serves nothing; the machine's turn runs one browser test at a time, so the host
    // starts past the lock rather than refusing the run.
    const nuxi = [process.execPath, "--bun", `${CLIENT}node_modules/.bin/nuxi`, "dev", HOST];

    host = spawn("sh", ["-c", '"$@" & read -r _; kill 0', "sh", ...nuxi, "--host", "127.0.0.1", "--port", String(port)], {
      cwd: CLIENT,
      detached: true,
      stdio: ["pipe", "pipe", "pipe"],
      env: { ...process.env, NUXT_TELEMETRY_DISABLED: "1", NUXT_IGNORE_LOCK: "1" }
    });

    let said = "";

    host.stdout?.on("data", (chunk) => (said = (said + chunk).slice(-4000)));
    host.stderr?.on("data", (chunk) => (said = (said + chunk).slice(-4000)));
    await until(() => answers(`${origin}/brain/1`), "the screen's host", 120_000).catch((error: Error) => {
      throw new Error(`${error.message}; it said:\n${said}`);
    });

    browser = await chromium.launch();

    const context = await browser.newContext({ viewport: WIDE });

    await context.addCookies([{ name: "nuxt-color-mode", value: "light", url: origin }]);
    page = await context.newPage();
    await page.route((url) => url.pathname.startsWith(`${RELAY}/`), answer);

    // The first load compiles the screen and may reload once its dependencies are bundled.
    seed();
    await page.goto(`${origin}/brain/1/book?layer=2`, { waitUntil: "load", timeout: 120_000 });
    await page.waitForSelector("[data-piece]", { timeout: 120_000 });
  }, 300_000);

  afterAll(async () => {
    await browser?.close();

    if (host?.pid !== undefined) {
      try {
        process.kill(-host.pid, "SIGTERM");
      } catch {
        // Already gone.
      }
    }
  });

  beforeEach(seed);

  describe("the pointer carries pieces and layers", () => {
    test("a piece carried in the layer view lands where its line stood, and stands there read again", async () => {
      await open("?layer=2");
      expect(await shown()).toEqual(["lore one", "lore two", "lore three", "lore four"]);

      await pick(piece("lore four"));
      await bring(piece("lore two"), "upper");
      expect(await settledLines("[data-piece]", ["", "before", "", ""])).toEqual(["", "before", "", ""]);

      // Over the index, the layer view marks no place of its own.
      await bring(layerRow("notes"), "middle");
      expect(await settledLines("[data-piece]", ["", "", "", ""])).toEqual(["", "", "", ""]);

      await bring(piece("lore two"), "upper");
      expect(await settledLines("[data-piece]", ["", "before", "", ""])).toEqual(["", "before", "", ""]);
      await page.mouse.up();
      await until(() => writes.length === 3, "the three writes");
      expect(writes.every((write) => write.method === "POST" && write.path.endsWith("/versions"))).toBe(true);

      await open("?layer=2");
      expect(await shown()).toEqual(["lore one", "lore four", "lore two", "lore three"]);
    }, 60_000);

    test("a layer carried among the layers lands where its line stood, and stands there read again", async () => {
      await open("?layer=2");
      expect(await layerNames()).toEqual(["persona-core", "lore", "notes"]);

      await pick(layerRow("notes"));
      await bring(layerRow("persona-core"), "upper");
      expect(await settledLines("[data-layer]", ["before", "", ""])).toEqual(["before", "", ""]);

      await page.mouse.up();
      await until(() => writes.length === 1, "the layer's write");
      expect(writes[0]!.method).toBe("PATCH");

      await open("?layer=2");
      expect(await layerNames()).toEqual(["notes", "persona-core", "lore"]);
    }, 60_000);

    test("a piece dropped on another layer moves there after its last piece, and on its own layer writes nothing", async () => {
      await open("?layer=2");

      await pick(piece("lore two"));
      await bring(layerRow("lore"), "middle");
      await page.mouse.up();
      // The screen read again comes after anything the drop would have written.
      await open("?layer=2");
      expect(writes).toEqual([]);

      await pick(piece("lore one"));
      await bring(layerRow("notes"), "middle");
      expect(await ringed(layerRow("notes"))).toBe(true);
      expect(await settledLines("[data-piece]", ["", "", "", ""])).toEqual(["", "", "", ""]);

      await page.mouse.up();
      await until(() => writes.length === 1, "the piece's write");
      expect(writes[0]!.body).toMatchObject({ layerId: 3 });
      expect(await ringed(layerRow("notes"))).toBe(false);

      await open("?layer=2");
      expect(await shown()).toEqual(["lore two", "lore three", "lore four"]);
      await open("?layer=3");
      expect(await shown()).toEqual(["note one", "lore one"]);
    }, 60_000);

    test("a persona piece dropped on the unfiled is asked first, and moves only once the question is answered yes", async () => {
      await open("?layer=1");

      const asked = page.getByRole("alertdialog").or(page.getByRole("dialog"));

      await pick(piece("persona one"));
      await bring(page.locator("[data-unfiled]"), "middle");
      expect(await ringed(page.locator("[data-unfiled] button"))).toBe(true);
      await page.mouse.up();
      await asked.waitFor();
      expect(await asked.innerText()).toContain(WORDS.brain.title.persona_save!);
      await page.keyboard.press("Escape");
      await asked.waitFor({ state: "hidden" });
      await open("?layer=1");
      expect(writes).toEqual([]);

      await pick(piece("persona one"));
      await bring(page.locator("[data-unfiled]"), "middle");
      await page.mouse.up();
      await asked.waitFor();
      await asked.getByRole("button").last().click();
      await until(() => writes.length === 1, "the persona piece's write");
      expect(writes[0]!.body).toMatchObject({ layerId: null });

      await open("?layer=unfiled");
      expect(await shown()).toEqual(["unfiled one", "persona one"]);
    }, 60_000);
  });

  describe("an org brain is read here and written on the organisation screen", () => {
    const said = WORDS.brain.hint.org_read_only!;
    const button = (name: string) => page.locator(`button[aria-label="${name}"]`);

    test("the base stands read-only, its line and its create button saying where it is written", async () => {
      await page.goto(`${origin}/brain/2/book`, { waitUntil: "load" });
      await piece(ORG_TEXT).waitFor();
      await page.locator("p", { hasText: said }).first().waitFor();
      expect(await button(said).isDisabled()).toBe(true);
      expect(await button(WORDS.brain.action.create!).count()).toBe(0);

      // The layer view's piece is neither carried nor moved, and the index carries and describes nothing.
      expect(await piece(ORG_TEXT).getAttribute("draggable")).toBe("false");
      expect(await button(WORDS.brain.action.up!).count()).toBe(0);
      expect(await button(WORDS.brain.action.down!).count()).toBe(0);
      expect(await layerRow("rules").getAttribute("draggable")).toBe("false");
      expect(await button(WORDS.brain.action.describe!).count()).toBe(0);

      // The memory open holds no edit and no status move.
      await page.goto(`${origin}/brain/2/list?memory=201`, { waitUntil: "load" });
      await button(WORDS.brain.action.all_versions!).waitFor();
      expect(await button(WORDS.brain.action.edit!).count()).toBe(0);
      for (const move of ["approve", "confirm", "done", "invalidate", "retract", "restore"]) {
        expect({ move, shown: await page.getByRole("button", { name: WORDS.brain.action[move]!, exact: true }).count() }).toEqual({ move, shown: 0 });
      }
      expect(writes).toEqual([]);
    }, 60_000);
  });

  describe("what a service of the deployment left stands read alone", () => {
    const HELD_TEXT = "A schedule goes to the schedule service, never the calendar.";

    test("the row carries its mark in the list and the layer view, and its row view offers no change and no move", async () => {
      rows.push({
        id: 90,
        type: "lore",
        text: HELD_TEXT,
        layerId: 3,
        position: 1,
        status: "active",
        heldBy: "application-a"
      });

      await page.goto(`${origin}/brain/1/list`, { waitUntil: "load" });

      const line = page.locator("tr", { hasText: HELD_TEXT });
      await line.first().waitFor();
      expect(await line.locator("[data-held]").count()).toBe(1);

      await page.getByText(HELD_TEXT).first().click();
      const note = page.locator("[data-held-note]");
      await note.waitFor();
      expect(await note.innerText()).toContain("application-a");

      // What the brain keeps from every other writer, the screen never offers: an edit, a status move, an end.
      for (const name of [
        WORDS.brain.action.edit!,
        WORDS.brain.action.done!,
        WORDS.brain.action.invalidate!,
        WORDS.brain.action.retract!,
        WORDS.brain.action.restore!
      ]) {
        // Exact, so an index row's own describe control is not taken for the row's edit.
        expect(await page.getByRole("button", { name, exact: true }).count(), name).toBe(0);
      }

      // In the layer view it is read: it is carried nowhere, and no place is made that would move it.
      await page.goto(`${origin}/brain/1/book?layer=3`, { waitUntil: "load" });
      const piece = page.locator("[data-piece]", { hasText: HELD_TEXT });
      await piece.first().waitFor();
      expect(await piece.locator("[data-held]").count()).toBe(1);
      expect(await piece.locator("button").count()).toBe(1);
    }, 90_000);

    test("a tab the service left behind reads, in the screen's own words, who keeps the row it tried to change", async () => {
      const KEEPING = "A saying the screen still shows as its own.";

      rows.push({ id: 91, type: "lore", text: KEEPING, layerId: null, position: 1, status: "pending" });
      keptFrom = 91;

      await page.goto(`${origin}/brain/1/list`, { waitUntil: "load" });
      await page.getByText(KEEPING).first().waitFor();

      await page.getByText(KEEPING).first().click();
      const rowReads = () => reads.filter((read) => read.path.endsWith("/memories/91")).length;

      await until(() => rowReads() > 0, "the row read on being opened");
      const readOnOpen = rowReads();

      // The row's own control for the act, with nothing typed: what is asked is the write the service refuses.
      await page.getByRole("button", { name: WORDS.brain.action.approve!, exact: true }).click();

      // The screen keeps no control that would try this on a held row; a tab written before the service
      // declared still meets the refusal, and reads whose row it is rather than a bare failure to save.
      await until(
        () => writes.some((write) => write.method === "PATCH" && write.path.endsWith("/memories/91")),
        "the move the row offered"
      );

      // The refusal reaches the reader in the screen's own words, on the island a console stands its notices on.
      // Whose row it is comes from the row read back, so this says a service of the deployment keeps it rather
      // than that the save failed.
      const notice = () => page.locator('[role="status"]').allInnerTexts();

      await until(async () => (await notice()).join(" ").includes(WORDS.brain.error.held), "the refusal in the screen's own words");
      expect((await notice()).join(" "), "the refusal is not told as a failure to save").not.toContain(WORDS.brain.error.save);

      // And the row stands as the brain keeps it: read again after the refusal, marked as its holder's, and
      // offering no move the screen would only be refused for.
      await until(() => rowReads() > readOnOpen, "the row read back after the refusal");
      const note = page.locator("[data-held-note]");
      await note.waitFor();
      expect(await note.innerText()).toContain("application-a");
      const approve = page.getByRole("button", { name: WORDS.brain.action.approve!, exact: true });

      expect(await approve.count(), "the move a held row no longer offers").toBe(0);
    }, 90_000);
  });

  describe("a fixed memory is not overwritten from the screen", () => {
    const FIXED_TEXT = "A rule of using the service stands as it is written.";
    const ENDING = [WORDS.brain.action.done!, WORDS.brain.action.invalidate!, WORDS.brain.action.retract!];
    const control = (name: string) => page.getByRole("button", { name, exact: true });
    const notices = () => page.locator('[role="status"]').allInnerTexts().then((said) => said.join(" "));

    test("the row carries its mark and offers no edit and no end until its fix is lifted", async () => {
      rows.push({ id: 92, type: "lore", text: FIXED_TEXT, layerId: null, position: 0, status: "active", fixed: true });

      await page.goto(`${origin}/brain/1/list`, { waitUntil: "load" });

      const line = page.locator("tr", { hasText: FIXED_TEXT });
      await line.first().waitFor();
      expect(await line.locator("[data-fixed]").count()).toBe(1);

      await page.getByText(FIXED_TEXT).first().click();
      const note = page.locator("[data-fixed-note]");
      await note.waitFor();
      expect(await note.innerText()).toContain(WORDS.brain.hint.fixed!);

      for (const name of [WORDS.brain.action.edit!, ...ENDING]) expect(await control(name).count(), name).toBe(0);

      expect(await control(WORDS.brain.action.confirm!).count()).toBe(1);

      await control(WORDS.brain.action.unfix!).click();
      await note.waitFor({ state: "detached" });
      expect(writes.map((write) => [write.method, write.path])).toEqual([["DELETE", "/brains/1/memories/92/fixed"]]);

      for (const name of [WORDS.brain.action.edit!, ...ENDING]) expect(await control(name).count(), name).toBe(1);

      await control(WORDS.brain.action.fix!).click();
      await note.waitFor();
      expect(writes[1]).toEqual({ method: "PUT", path: "/brains/1/memories/92/fixed", body: { actorName: "screen" } });
    }, 90_000);

    test("the layer view carries a fixed piece nowhere, and a drop that would write it writes nothing", async () => {
      rows.find((row) => row.text === "lore two")!.fixed = true;

      await open("?layer=2");

      expect(await piece("lore two").locator("[data-fixed]").count()).toBe(1);
      expect(await piece("lore two").getAttribute("draggable")).toBe("false");
      expect(await piece("lore two").getByRole("button", { name: WORDS.brain.action.up!, exact: true }).count()).toBe(0);
      expect(await piece("lore one").getByRole("button", { name: WORDS.brain.action.down!, exact: true }).isDisabled()).toBe(true);

      await pick(piece("lore four"));
      await bring(piece("lore two"), "upper");
      await page.mouse.up();
      await until(async () => (await notices()).includes(WORDS.brain.error.fixed!), "why nothing was written");
      expect(writes).toEqual([]);
    }, 60_000);

    test("teaching offers a fixed memory no strengthening and no contradiction", async () => {
      rows.find((row) => row.text === "lore two")!.fixed = true;

      await open("?layer=2");
      await page.keyboard.press("n");
      await page.getByRole("menuitem", { name: WORDS.brain.action.teach! }).click();

      const dialog = page.getByRole("dialog");

      await dialog.getByRole("textbox", { name: WORDS.brain.field.text! }).fill("Lore two is told otherwise.");
      await dialog.getByRole("button", { name: WORDS.brain.action.similar!, exact: true }).click();

      const candidate = dialog.locator("li", { hasText: "lore two" });

      await candidate.getByRole("button").click();
      await page.getByRole("listbox").waitFor();
      expect(await page.getByRole("option").allInnerTexts()).toEqual([
        WORDS.brain.judgement.unrelated!,
        WORDS.brain.judgement.duplicate!
      ]);
      await page.keyboard.press("Escape");
    }, 60_000);

    test("a row fixed by another writer refuses the move asked for, in the screen's own words", async () => {
      rows.push({ id: 93, type: "lore", text: FIXED_TEXT, layerId: null, position: 0, status: "active" });
      fixedElsewhere = 93;

      await page.goto(`${origin}/brain/1/list`, { waitUntil: "load" });
      await page.getByText(FIXED_TEXT).first().click();
      await control(WORDS.brain.action.done!).click();

      const dialog = page.getByRole("dialog");

      await dialog.getByRole("button", { name: WORDS.brain.action.done!, exact: true }).click();
      await until(async () => (await notices()).includes(WORDS.brain.error.fixed!), "the refusal in the screen's own words");
      await dialog.waitFor({ state: "hidden" });
      await page.locator("[data-fixed-note]").waitFor();
      expect(await control(WORDS.brain.action.done!).count()).toBe(0);
    }, 90_000);
  });

  describe("a promise's schedule is changed on its memory", () => {
    test("a changed time is read back first, then saved with every part the fields do not show", async () => {
      const schedule = {
        zone: "Etc/UTC",
        rules: [{ every: { n: 1, unit: "day", from: "calendar", times: [{ at: "09:00:00" }] }, start: "2027-01-04T09:00:00" }],
        except: [{ dates: ["2027-01-11"] }]
      };

      rows.push({ id: 94, type: "lore", text: "Water the plants.", layerId: 3, position: 9, status: "active", schedule });

      await page.goto(`${origin}/brain/1/list?memory=94`, { waitUntil: "load" });
      await page.locator("[data-schedule-edit]").click();

      const dialog = page.getByRole("dialog");
      const save = dialog.locator("[data-schedule-save]");

      await save.waitFor();
      expect(await save.isDisabled()).toBe(true);
      await dialog.getByRole("textbox", { name: WORDS.brain.schedule.field.times! }).fill("10:30");
      await dialog.locator("[data-preview]").waitFor();
      await save.click();

      const written = () => writes.find((write) => write.path === "/brains/1/memories/94/versions");

      await until(() => written() !== undefined, "the schedule's write");
      expect(written()!.body).toEqual({
        actorName: "screen",
        schedule: { ...schedule, rules: [{ ...schedule.rules[0]!, every: { ...schedule.rules[0]!.every, times: [{ at: "10:30" }] } }] }
      });
      await dialog.waitFor({ state: "hidden" });
    }, 90_000);
  });
});
