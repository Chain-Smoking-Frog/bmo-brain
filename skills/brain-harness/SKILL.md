---
name: brain-harness
description: How the bmo-brain MCP server's tools keep and read an agent's long-term memory, find its brain, read a turn's recall, write and version memories about subjects, close one that stopped holding, consolidate episodes, fold a session, and render a person's sheet or the persona.
---

# brain-harness

The brain is an agent's long-term memory. A **brain** belongs to an account and an agent; it holds **subjects**
(what a memory is about: a person, a room, a document, found by `type` and `key`, a person also by every key
joined to theirs), **layers** (its table of contents) and **memories**, one row a version: a correction is a new
version, a fact that stopped holding is invalidated, nothing is deleted.

## Which tools

- A chat session served by the tool host calls the hosted entries `bmo/brain_list`, `bmo/brain_similar`,
  `bmo/brain_recall`, `bmo/brain_learn`, `bmo/brain_episode`, `bmo/brain_move`, `bmo/brain_fix`,
  `bmo/brain_unconsolidated`, `bmo/brain_consolidated`, `bmo/brain_fold`, `bmo/brain_duplicates`,
  `bmo/brain_merge` and the `bmo/memory_*` entries. Their manuals, handed with the first call, say how: they find the brain for you and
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
  Types in use: `fact`, `rumor` (only heard), `situation` (a rule for a situation), `episode` (what happened),
  `name`, `promise`, `check` (a thing to verify each time), `followup`, `state`, `tip` (a lesson: when this
  happens, do that), `reflection`, or your own word; `brain_types` lists the ones in use, so one meaning keeps
  one spelling.
- **`recallCondition`** is the situation in which a memory is needed, in a few English words: a recall whose
  turn words hold them hands the memory though neither its words nor its subjects name it.
  **`releaseCondition`** is the situation that ends it: a turn whose words hold it invalidates the memory.
  Leave either out when you do not know it.
- **Judge a fact before writing it:** `brain_similar` with the candidate's words and subjects answers the live
  memories like it; `brain_learn` with your judgement (`confirms`, `strengthens`, `replaces`, or none for a new
  one) and the `source` (`own`, `owner`, `told`, `inferred`) applies it whole. A `told` or `inferred` learning
  is written as a rumor and closes nothing.
- **Correct with `brain_memory_version`,** never with a second row: the old version is superseded and kept.
  **Close with `brain_memory_move`:** `done` for a promise kept, `invalidated` for a fact that stopped holding;
  `active` approves a `pending` row.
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
| `conflict` | the row is not live, or a holder keeps it (the `error` names the holder): read the live version and act on it; never write over a holder's row |
| `failed` | the service failed: call once more, then report the `error` |
