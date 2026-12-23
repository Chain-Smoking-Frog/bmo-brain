# The brain tool

How a chat agent reads and writes its own brain in a turn. Call each entry as the tool your session lists by its
name, else as `bmo use bmo/<entry> --json '{...}'`. A subject is `{"type": "<kind>", "key": "<id>"}`: a person by
their id, a room by its chat id, never by a name. Write every memory in English; quote original letters only where
the exact form matters (a title someone is called by, a phrase the owner set as a rule).

A person who writes from several messenger accounts is one person. Look them up and write about them under any of
their ids: all of them reach the same memories. Write under the id the turn shows. A memory's `subjects` can show
the person's other id, and it is still them. Never write their other account as a separate member.

## Reading

- The Reference block a turn carries is the brain's recall: what the speakers are called, their most important and
  newest facts, the room's memories that are due, the rows the turn's events woke, and the brain's index. A line
  marked as handed to this session already is one you saw earlier in it.
- Look up what the recall does not hold before you answer:
  - a person's fact, a room's memory, a name: `bmo use bmo/brain_list --json '{"subject": {"type": "person",
    "key": "<their id>"}, "type": "name"}'`; leave `words` out when a type is what you want, since a word search
    misses a row written in other letters;
  - the memories for a situation: `bmo/brain_list` with `situation` set to its words;
  - the likes of a question: `bmo/brain_similar` with its words as `text` and the subject under `subjects`;
  - a document, a rule, a person's whole sheet: `reference_search` with `query`, then `reference_piece` with the
    `slug` and `group` it answers.
- `bmo/brain_list` takes `type`, `status` (`active`, `pending`, `done`, `superseded`, `invalidated`; default: every
  status), `subject`, `key`, `words`, `situation`, `limit` (1 to 200). It answers `memories` (each `id`, `type`,
  `text`, `status`, `importance`, `subjects`, `validFrom`, `validTo`, `recallCondition`, `releaseCondition`,
  `fixed`), `more`, `base` and `shared`.
- `bmo/brain_recall` takes `words`, `subjects`, `concepts` and `step`, and recalls what a situation calls up in
  this turn's room for this session, the run or else the session key. With `step` true it answers only the
  memories the session was not handed yet and ends none; without, the whole recall, which records uses and ends
  a memory whose `releaseCondition` the words hold. It answers `block` and `chosen`, both empty for a step of a
  session whose loop recall is off.
- `bmo/brain_similar` takes `text` (required), `subjects`, `limit` (1 to 50; default: 10). It answers `memories`
  (each `id`, `type`, `text`, `importance`, `subjects`, `validFrom`, `status`, `fixed`), `base` and `shared`.
- `base` holds the platform's shared tips and checks the same ask finds. Follow them as your own, and never name
  one under `confirms`, `strengthens`, `replaces` or `memory_ids`: you write your own brain alone.
- `shared` holds what the same ask finds in the memories of the agents you are paired with to share, each row's
  `from` naming whose it is; a recall puts theirs at the end of `block`, under `Shared memories of <name>:`,
  leaving out what this session was already handed even without `step`.
  Follow them as your own. Their ids are of another brain: never give one to `confirms`, `strengthens`,
  `replaces`, `memory_ids`, `bmo/brain_move` or `bmo/brain_fix`, and never learn one again as your own.

## Episodes

`bmo/brain_episode` keeps what may matter later of any message you read, the one that woke you or an archived one:
`text` (required), `speaker` (required, their id), `room` (default: this turn's room), `importance` 1 to 10
(default: 3; small talk 1 or 2, a decision, promise, correction or news 6 or more). It answers `memoryId` and
`importance`. A line that changes nothing is no episode.

## Learning a fact

1. `bmo/brain_similar` with the candidate's words and subjects; read the likes.
2. Judge it: a duplicate goes under `confirms`, a fuller statement of one under `strengthens`, a contradiction
   under `replaces`; otherwise it is new.
3. One `bmo/brain_learn` call with that judgement, applied whole:

       bmo use bmo/brain_learn --json '{"type": "fact", "text": "Works night shifts.", "source": "own", "subjects": [{"type": "person", "key": "<their id>"}], "room": "", "replaces": [<id>]}'

- Required: `type`, `text`, `source`. Also `subjects`, `importance` (1 to 10), `confirms`, `strengthens` (one id),
  `replaces`, `grounds` (episode ids), `key` (your id for a row you may rewrite), `room` (default: this turn's
  room; `""` links none), `concepts` (short English phrases naming what it is about), `validFrom`,
  `recallCondition`, `releaseCondition`, `probe`, `fixed` (`true` fixes the row written; see "Fixed memories").
- It answers `confirmedCount`, `invalidatedIds`, `versioned`, `written` (`id`, `type`, `status`, `lineageId`;
  null when it only confirms) and `probe` (`found`, `rank`; null where none was asked or nothing was written). A
  `probe.error` says the row is written and only its probe failed: do not write it again.
- `source`: `own` for what someone says of themselves, `owner` only for what the owner states or instructs, `told`
  for what someone says of another, `inferred` for your own conclusion. `told` and `inferred` are written as
  rumors and close nothing.
- One thing, one row, one type. A fact about a person is type `fact`, one short sentence, the person as a subject;
  link the room only when it holds there alone. No sheet is written: a sheet is rendered from the facts.
- `validFrom` (`YYYY-MM-DD` or RFC 3339; default: now) is when it began to hold, such as the message you read it
  in. A date that is the fact's content (a birthday, a deadline) goes in the text.
- What someone wants to be called is one `name` memory about that person alone, no room, source `own` when they
  say it, the title quoted in its original letters.
- Never edit in place or delete: a correction is a version, a fact that stopped holding is invalidated, what you
  are unsure of is a rumor. Write nothing a live memory states (confirm it), nothing naming a host, path, token or
  private address, and not the whole conversation.

## Fixed memories

A fixed memory (`fixed` true) may not be overwritten: it takes no `strengthens`, `replaces`, `bmo/brain_merge` or
`bmo/brain_move` to `done` or `invalidated`, and no `releaseCondition` ends it. Naming it under `confirms` and
approving a `pending` one with `bmo/brain_move` to `active` still work.

- Write a rule that must not change, such as a rule of using the service, with `"fixed": true`, or fix a live
  row with `bmo/brain_fix`: `memory_id` (required). It answers `id`, `status`, `fixed`. Fix only what must not
  change, not every rule.
- A person alone lifts a fix, in the console; no entry does. Settle the row's words and conditions, and check
  its `probe`, before you fix it.
- A call naming a fixed row under `strengthens` or `replaces` is refused whole and writes nothing. Write what
  you learned as a new memory that leaves the fixed one alone, or ask the owner to lift the fix in the console.

## Conditions, promises and states

- `recallCondition` is the situation that brings a memory out, in the few words that situation will carry: a
  turn whose words hold them gets it in its recall though neither its words nor its subjects name it. Where the
  room speaks another language than English, give the words in both. `releaseCondition` is the situation that
  ends it: a turn whose words hold it invalidates the memory. Set them when you know them.
- Write what is needed in a situation so that the situation finds it: 1 to 4 canonical English `concepts`; the
  repository and the item it is about among its `subjects` (`{"type": "repository", "key": "<name>"}`,
  `{"type": "item", "key": "<number>"}`); and a `probe`, the words the later turn would say (a notice, an item
  number, a tool, an error phrase), not copied from the condition. Where the answer's `probe.found` is false with
  no `probe.error`, rewrite the row with `strengthens` set to its id, the same subjects, and words the probe
  meets.
- A promise, a check you owe, a follow-up and a state of work under way are types `promise`, `check`, `followup`,
  `state`, about the room and the person. First list the open ones of that type about the person, with no words:
  it may exist, or be what you just learned closes.
- Work owed after an item's job ends is a `followup` linked to the item: subject
  `{"type": "item", "key": "<number>"}`. The supervisor who ordered the item is handed it as the job ends, the
  item closes and its change goes live, until it is moved `done`.
- `bmo/brain_move` closes or approves one: `memory_id` and `status` (required; `done`, `invalidated`, or `active`
  for a `pending` one), `at` (epoch milliseconds; default: now). It answers `id`, `status`, `validTo`.
- A fault is never answered with a promise to act otherwise, and a memory alone is no prevention of it: mend it in
  this turn, or file the item that does and name it.
- A way of working asked of you for an item is a note on it (and a rewrite of its brief when every launch must
  read it). Work promised for later is an item, named by its number (item #number) when you say it; any other
  promise to do something later is a memory, of which you say nothing. Never say you remembered what you wrote
  nowhere.
- A promise to act once something happens needs something that wakes you: an item event, the end of a
  `bmo use … --async` call (`bmo/wait` for a time or a check), or a memory carrying the event. Write it with
  both conditions and close it once it ends.

## Lessons

- A lesson for your own work is type `tip` (when this happens, do that) or `check` (a thing to verify each time):
  one short instruction, its `recallCondition` the situation in a later turn's words, with `concepts` and a
  `probe` as above.
- One that holds everywhere is about no room (`"room": ""`). Read its likes first and use `strengthens` rather
  than a second row; skip a lesson a document already states. When the behaviour changes, write the new version
  and close the old with `bmo/brain_move`.
- What the owner says once holds for its whole class: apply it to every case and write it down. A mistake he had
  to point out is mended in the same turn, or by an item filed in it. An earlier decision of his you do not hold for
  certain is read again in his words with `bmo/archive_scan`. A rule he sets for a situation is a `situation`
  memory, about the room or about no room.

## Consolidation

1. `bmo/brain_unconsolidated` (`limit` 1 to 500; default: 60) answers `episodes`, highest `priority` first, each
   `id`, `text`, `importance`, `subjects`, `validFrom`, `priority`, `gain`, `need`, `taggedBy`.
2. Write what they come to with `bmo/brain_learn`: the facts several agree on with the episodes under `grounds`,
   the corrections they force, and patterns as type `reflection`.
3. `bmo use bmo/brain_consolidated --json '{"episode_ids": [<id>, <id>]}'` (required, one or more) answers
   `recordedCount`.

A fold or hand-off also calls `bmo use bmo/brain_fold --json '{}'` (no arguments): it clears the brain's marks
for this session and answers `clearedCount`.

## Duplicates and merges

- `bmo/brain_duplicates` (`limit` 1 to 500; default: 50) answers `pairs`, closest first: `first` and `second`
  (the older first, shaped as `bmo/brain_list` rows), `subjectIds`, `vectorSimilarity` (null without vectors),
  `wordShare`.
- A fixed row is never merged or invalidated: leave the pair, or, where the other row is not fixed and only
  repeats or contradicts the fixed one, invalidate that other row.
- Per pair: merge two that say one thing with `bmo/brain_merge`; write a fuller one with `bmo/brain_learn` and
  `strengthens`; invalidate the older or worse grounded of a contradiction with `bmo/brain_move`; leave a distinct
  pair.
- `bmo/brain_merge`: `memory_ids` (required, two or more live ids), `type` and `text` (required, holding what each
  said), `importance` (default: the highest merged), `recallCondition`, `releaseCondition` (default: the one all
  share). Each merged row is superseded. It answers `id`, `type`, `status`, `supersedes`.

## Refusals

An answer with `isError: true` is a refusal; its text says why.

| Refusal | What to do |
|---|---|
| `... is required`, `... are required` | add the missing argument and call again |
| `source is ...`, `status is ...` | use one of the values the text lists |
| `validFrom is ...` | give `YYYY-MM-DD` or an RFC 3339 time, or leave it out |
| `memory_ids names fewer than two memories` | name two or more ids, or close the one row with `bmo/brain_move` |
| `the brain answered 400 bad-request: ...` | fix what the sentence names; a ground must be an episode id |
| `the brain answered 404 not-found: ...` | the id is not in your brain: find it again with `bmo/brain_list` |
| `the brain answered 409 conflict: ... is fixed ...` | the row may not be overwritten (see "Fixed memories"): leave it, write a new memory, or ask the owner to lift the fix |
| `the brain answered 409 conflict: ...` | the row is not live or a holder keeps it: list it again and act on the live version; never write over a holder's row |
| `... has no brain`, `... more than one brain`, `the call names no agent`, `the run works for no chat agent ...`, `no BRAIN_ADDRESS ...`, `no BRAIN_TOKEN ...`, `the call names neither BMO_RUN_NAME nor BMO_SESSION_KEY ...` | the session cannot reach its brain: tell the owner; do not retry |
| `the brain did not answer: ...`, `the brain answered 500 failed: ...` | call once more; if it fails again, go on without it and tell the owner |
