---
name: brain-harness
description: How the bmo-brain MCP server's tools keep and read an agent's long-term memory, find its brain, read a turn's recall, write and version memories about subjects, close one that stopped holding, consolidate episodes, fold a session, and render a person's sheet or the persona.
---

# brain-harness

The brain is an agent's long-term memory. A **brain** belongs to an account and an agent; it holds **subjects**
(what a memory is about: a person, a room, a document, found by `type` and `key`, a person also by every key
joined to theirs), **nodes** (a `situation`, one broad frame, or a `matter`, each with the short phrasings it is
found by; memories are tied to them), **layers** (its table of contents) and **memories**, one row a version: a correction is a new
version, a fact that stopped holding is invalidated, nothing is deleted.

## Which tools

- A chat session served by the tool host calls the hosted entries `bmo/brain_list`, `bmo/brain_similar`,
  `bmo/brain_recall`, `bmo/brain_learn`, `bmo/brain_schedule`, `bmo/brain_episode`, `bmo/brain_move`, `bmo/brain_confirm`,
  `bmo/brain_fix`,
  `bmo/brain_unconsolidated`, `bmo/brain_consolidated`, `bmo/brain_fold`, `bmo/brain_conflicts`,
  `bmo/brain_settled`, `bmo/brain_duplicates`,
  `bmo/brain_merge`, `bmo/brain_apart` and the `bmo/memory_*` entries. Their manuals, handed with the first call, say how: they find the brain for you and
  take no `brainId`.
- A harness with the `bmo-brain mcp` server registered calls the server's tools below, by the names the server
  lists (`brain_recall`, `brain_memory_write` and the rest). Every tool of a brain's route takes `brainId`
  (and `memoryId`) beside the route's own fields.

The discipline of a turn, which a chat agent's system prompt carries, is `every-turn.md` beside this skill.

## Pages and times

Every time is epoch milliseconds, and every list is a page: `items` and `more`; pass the last `id` as `after`
for the next page. `labels` is your own metadata, strings to strings, which the brain never reads.

## The server's tools

- **Find the brain first:** `brain_brains` with `accountKey` and `agentKey`; `brain_brain_add` when it answers
  none.
- **Before answering, call `brain_recall`** with the room (`type` `room`, its key), the speakers (`type`
  `person`, their keys), the turn's words, your `sessionKey` and when the session opened. Read the answer's
  `block`; a row marked as handed to this session already is one you have seen in it.
- **Write with `brain_memory_write`:** `type`, `text`, the `subjects` it is about (each `type` and `key`,
  made when missing), `importance` 1 to 10, and your `actorName`. Give a `key` to a memory you may rewrite.
  Types in use: `fact`, `rumor` (only heard), `rule` (what to do in a situation), `episode` (what happened),
  `name`, `promise`, `check` (a thing to verify each time), `followup`, `state`, `tip` (a lesson: when this
  happens, do that), `reflection`, or your own word; `brain_types` lists the ones in use, so one meaning keeps
  one spelling.
- **Say when a memory is needed by its nodes:** `situations`, `matters` and `ends` of `brain_learn`, each a
  node's `id` or its `text` with `phrasings` (in each language it is spoken of in). A situation is one broad
  frame, such as "Someone asks me to do something": who and what are not part of it, but subjects and matters.
  `brain_similar` answers the nodes near a candidate; a `similar-node` refusal names near ones, to be named by
  `id` or passed over with `new`. `brain_node_add`, `brain_node_link`, `brain_node_unlink` and
  `brain_node_phrasing_add` change nodes and ties, and `brain_memory_merge` joins two nodes of one type.
- **A recall closes nothing.** A memory the turn may have ended is named under `ending`: check, then close it.
  `only` asks for `instructions` or `memories` alone, and `explain` with `record` false says which nodes brought
  each memory and what the budget left out.
- **Judge a fact before writing it:** `brain_similar` with the candidate's words and subjects answers the live
  memories like it; `brain_learn` with your judgement (`confirms`, `strengthens`, `replaces`, or none for a new
  one) and the `source` (`own`, `owner`, `told`, `inferred`) applies it whole. A `told` or `inferred` learning
  is written as a rumor and closes nothing.
- **Correct with `brain_memory_version`,** never with a second row: the old version is superseded and kept.
  **Close with `brain_memory_move`:** `done` for a promise kept, `invalidated` for a fact that stopped holding;
  `pending` with a `reason` holds a live `rule` or `situation` back until a person approves it in the console;
  `active` approves a row first written `pending`.
- **A promise on something happening (`on`) rings as it is told of late,** where its `offset` has passed by then; with a
  `count` or `unless` it waits its whole `offset` from the telling. In a pause with an `until`, or before one was set, it
  rings once as the pause ends, or after its `offset` where that is later. Told late in one without, it rings only where
  its `offset` ends after the resume; told late before that, it still rings once resumed. With a `shift`, a telling or an
  end on a day off waits for the next working day.
- **Settle orders that contradict:** `brain_conflicts` answers the pairs of the owner's orders that may, the one given
  first as `first` (`givenAt` and `wordings` say when; a `writtenAt` much later than its `at` is a wording dated back or
  brought by a brain file). Talking with the owner, hold back the older of two that do, tell them in that turn, then
  record the pair with `brain_conflicts_settled` as `told`. In a sleep, or any turn the owner does not read, keep this
  order: write the notice first (a `rule` about the owner, `source` `inferred`, saying which order is held back and for
  which), then hold the older back, then record `told`. A fixed order is told of and not held back. Record `together`
  where both can be kept. Where the held order has a `schedule`, tell the owner that its times stop too, that a promise
  near it waits until it is approved or closed, and that a single time passing meanwhile never rings: give a new one
  after the approval where it is still wanted. An order learned again under `replaces` takes its `schedule` anew, and a
  promise near the held one does not follow it: its turns from there end. Give that promise a `near` on the new id
  (`brain_memory_version` with its `schedule`), or learn it again where it has closed already.
- **A pair marked `reopened` is the owner's to decide:** they were told of it, and since then the held-back order was
  approved, a fix lifted or one of the two worded anew or replaced by an order learned in its place. Hold nothing back
  on your own again; ask them, in a sleep by one notice where none about the two stands yet. Then hold back the one
  that gives way and record `told`, record `together`, or close the one that ended. `brain_conflicts` with `verdict`
  lists the live pairs settled so.
- **Consolidate when the recall says it is due:** `brain_unconsolidated` reads the episodes highest priority
  first, `brain_learn` writes what they come to with the episodes under `grounds`, and `brain_consolidated`
  marks them.
- **When the session folds,** call `brain_fold` with its `sessionKey`, so its marks clear.
- **A person's sheet is rendered, never written:** `brain_sheet` with the person's subject id (and a room's
  subject id as `roomId`) renders their live names first, then their live facts, most important and newest
  first; with `limit`, only the first that many facts. Write a name or a fact about them, one per thing, to
  change it.
- **`brain_persona`** renders the agent's persona; `brain_subjects`, `brain_layers` and `brain_memories_list`
  read the tables.

## Failures

A failure comes back as a tool error whose text is JSON: `status`, `code` and `error`, the route's own.

| `code` | What to do |
|---|---|
| `bad-request` | fix the argument the `error` names and call again |
| `unauthorized` | the server's token is wrong or missing: tell the harness's owner; no call succeeds until it is fixed |
| `not-found` | nothing has that id or key: find it again with `brain_brains`, `brain_subjects` or `brain_memories_list` |
| `conflict` on `brain_conflicts_settled` | nothing was recorded. Neither order of a pair named `told` is held back or fixed: hold the older back first, or record `together`. One of them is no longer live: read the order that stands now and record that pair where the two still contradict |
| `conflict` naming a row held back | it takes no fix and no other type; what the owner said is learned anew with its id under `replaces`, not `strengthens` |
| `conflict` on `brain_memory_merge` saying a row is pending | approve it or close it before the merge; one held back only a person approves, in the console |
| `conflict` | the row is not live, or a holder keeps it (the `error` names the holder): read the live version and act on it; never write over a holder's row |
| `failed` | the service failed: call once more, then report the `error` |
