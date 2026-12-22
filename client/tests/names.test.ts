import { expect, test } from "bun:test";

import { typeSearchNames } from "../app/domain/brain-names";

// The names the screen sends with the words so a type is found by the name it shows.

const PACK: Record<string, string> = {
  "brain.type_name.fact": "Fakt",
  "brain.type_name.tip": "Tip",
  "brain.type_name.lore": "Kunde"
};

test("each type is sent under its shown name, but for one unnamed or named by its own word", () => {
  expect(typeSearchNames((key) => PACK[key]!, (key) => key in PACK)).toBe("fact=Fakt,lore=Kunde");
});
