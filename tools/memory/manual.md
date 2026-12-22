# The memory tool

How to read and write a room's memories: promises, checks, follow-ups, rules and states. Call each entry as
the tool your session lists by its name, else as `bmo use bmo/<entry> --json '{...}'`. Write the text in English.

## Naming a memory

`memory` is a memory's id (all digits) or its key (the `slug` it was kept with). A key finds only an `active` or
`pending` row; name a closed memory by its id.

## Entries

- `bmo/memory_list`: `type` (`promise`, `check`, `followup`, `rule`, `state`; default: every type; `rule` also
  lists the older rows of type `situation`), `all`
  (`true` adds done and invalidated rows; default: `false`, active rows only), `chat` (a room's chat id; default:
  this turn's room), `global` (`true` reads the rows tied to no room instead; default: `false`). It answers
  `lines`, one row each as `#<id> [<type>] <text>`, or `No memories stand.` when there are none. A fixed row,
  one that may not be overwritten, reads `#<id> [<type>, fixed] <text>`: `memory_update`, `memory_done`,
  `memory_retire` and `memory_candidate` on it are refused.

      bmo use bmo/memory_list --json '{"type": "promise"}'

- `bmo/memory_add`: `type` (required, one of the five above), `action` (required, the row's text), `situations`
  and `matters` (the nodes that bring it to mind, each `{"id": <id>}` or `{"text": "...", "phrasings": [...]}`),
  `slug` (a key to name it by later), `chat` (default:
  this turn's room), `global` (`true` ties it to no room; default: `false`), `for` (the person's id). `by` and
  `message` are accepted and ignored. It answers `memoryId`, `type`, `status`, `nodes`.

  A situation is one broad frame, such as "Someone asks me to do something": who and what are not part of it.
  The row's room and person are linked apart, and what it is about goes under `matters`. A rule for a situation
  is a `rule` tied to it. Where a node you name is near one that stands, the call is refused naming the near
  ones: use that `id`, or say `"new": true`.

      bmo use bmo/memory_add --json '{"type": "rule", "action": "Ask which day first.", "situations": [{"text": "Someone asks me to book something"}]}'
      bmo use bmo/memory_add --json '{"type": "followup", "action": "Send the venue list once it is booked.", "for": <person id>, "slug": "venue-list"}'

- `bmo/memory_update`: `memory` and `action` (both required); `action` replaces the text whole as a new version.
  It answers `memoryId` (the new version's), `lineageId`, `status`.
- `bmo/memory_done`: `memory` (required), `text` (the words it ended on, when they differ). It answers
  `memoryId`, `status`.
- `bmo/memory_retire`: `memory` and `why` (both required); marks it invalidated and keeps the reason. It answers
  `memoryId`, `status`.
- `bmo/memory_revive`: `memory` (required, the closed memory's id); writes it again as a new active version. It
  answers `memoryId`, `lineageId`, `status`.
- `bmo/memory_candidate`: `memory` and `why` (both required); marks it `pending` until a person approves it. It
  answers `memoryId`, `status`.

Every entry but `memory_list` and `memory_add` also accepts `chat`, `global` and `message` and ignores them.

## Refusals

An answer with `isError: true` is a refusal; its text says why.

| Refusal | What to do |
|---|---|
| `... is required` | add the missing argument and call again |
| `type is ...` | use `promise`, `check`, `followup`, `rule` or `state` |
| `the arguments did not read: ...` | fix the argument the text names: its name or its JSON type |
| `no live memory has the key ...` | list with `bmo/memory_list` (`"all": true` for closed rows) and name it by its id |
| `more than one live memory has the key ...` | name it by its id from `bmo/memory_list` |
| `no memory with id ... was found` | list again and take the id from a line |
| `the memory id "..." does not read` | the digits are too many for an id: take the id from a `bmo/memory_list` line |
| `the brain holds more than one room subject ...` | name no `chat`, or tell the owner the room is kept twice |
| `the brain answered 409 conflict: ... is fixed ...` | the row may not be overwritten: leave it, add a new row with `bmo/memory_add`, or ask the owner to lift the fix in the console |
| `the brain answered 409 conflict: ...` | the row is not live or a holder keeps it: list again and act on the live version; never write over a holder's row |
| `the brain answered 409 similar-node: ...` | use the near node's `id`, or say `"new": true` |
| `the brain answered 400 bad-request: ...` | fix what the sentence names |
| `... has no brain`, `... more than one brain`, `the call names no agent`, `no BRAIN_ADDRESS ...`, `no BRAIN_TOKEN ...` | the session cannot reach its brain: tell the owner; do not retry |
| `the brain did not answer: ...`, `the brain answered 500 failed: ...` | call once more; if it fails again, tell the owner |
