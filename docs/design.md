# The brain's design

This document states the shape of the brain: what it holds, whose it is, how a memory is written, kept,
weakened, superseded and read back, and what the brain does on its own. `docs/boundary-api.md` states the
routes, events, tools and codes that realise this shape.

## What the brain is

A brain is one agent's long-term memory. The service keeps many brains, each owned by an account and
belonging to one agent of that account, to one unit of an organisation (「Org brains」), or to the platform
as the base every agent may read (「The base」), and serves them over HTTP. Everything an agent reads about the
world beside the conversation in front of it is a memory in its brain: episodes, facts, tips, rules,
situation rules, its knowledge, its persona and its lore. Nothing an agent reads is a file, and nothing it
reads about a person is a sheet kept apart: a person's standing sheet is rendered from their names and the
facts about them. A memory may also be a promise with a time, for which the brain wakes its agent
(「Schedules」).

- **One table of memories, with a type on each row.** Episodes, facts, situation rules, persona pieces and
  the rest are values of `type`, never tables of their own. No table stands for one feature.
- **A fact is one row, and a change is a new row.** A row is never deleted and its words are never edited in
  place. A correction writes a new version that supersedes the old one, and a fact that no longer holds is closed
  and hidden, with the moment it stopped holding. Who changed what, and when, is read off the versions.
- **The agent writes its memories as it reads.** The chat agent, the supervisor of its rooms, reads every message
  of them anyway, so it decides at that moment what the brain learns and writes it through the brain's tools; the
  discipline of a turn is a short text the brain ships and the agent's system prompt carries, and how each kind
  of memory is written is the brain tool's manual, handed with the tool's first call in a session. The brain supplies the
  judgement's material, the live memories like a candidate, and does the judgement's mechanics: a confirmation, a
  version, a closed fact, a new row, in one call. The brain calls one unit alone, the receiver that wakes an agent
  for a promise (「Schedules」), and judges by itself only inside a tending a caller asked for (「Tending」).
- **Per turn it hands out a short block,** chosen by relevance to the turn under a token
  budget, never the whole store, and never anything that goes into a system prompt. The persona is the one
  exception: it is rendered on demand as the same bytes every time, so a prompt built on it keeps its cache.

The common wire format and the API design rules are bmo-chat's `docs/conventions.md`; the brain keeps them.

## Whose a brain is

- **A brain is keyed by its account and its agent.** `accountKey` is the account's opaque key as the caller
  gives it; `agentKey` is the agent's opaque key as the agency registers it. The brain reads
  neither:
  it only separates by them.
- **A brain is of one kind,** `agent` or `org`, set when it is made and never changed. An org brain is keyed
  the same way, by the company as its account and the unit as its agent (「Org brains」). One pair of keys
  names one brain whatever its kind, and a caller finding an agent's brain asks for the kind `agent`, so an
  org brain never answers for an agent.
- **A brain made unlisted stays out of a listing that names no agent's key,** so a list to choose from leaves
  it out; it is found by its agent's key and read by its id as any brain is.
- **One account sees its own brains alone.** A caller names the brain it reads or writes in the path, and
  every member of that brain carries the brain's id. Two agents of one account have two brains, each written by
  its own agent alone and read by the other only where they are paired (「Shared reading」); no account lists or
  writes another's.
- **A caller reads an agent's memories from that agent's brain alone.** It finds the brain by the account that
  owns the agent and the agent's key, and never answers one agent, of any account, from another agent's brain.
  An agent's key that stands under more than one account names no brain until the account is given, and an agent
  the service keeps no brain for has no memories to read; a caller answers it nothing rather than another
  brain's. The one exception is the shared layers: a caller that selects a turn's reference for an agent reads,
  beside that agent's own brain, the org brains of the units the person the agent serves belongs to, and only
  what stands there for that person (「Org brains」), and the platform's base (「The base」), each where the
  delegation chain lets that person read it (「The layers a reading takes」). Another agent's brain is read for
  an agent only where the two are paired to share, and only by the shared reading (「Shared reading」).
- **The brains stand in one store,** the service's own PostgreSQL database, every row keyed by its brain,
  so one set of migrations serves every brain. The unit a brain moves in, is backed up in and is let go in
  is the brain itself, and its portable form is the brain file (「Export and injection」).
- **An account's brains go with the account.** Where a caller deletes an account for good, every agent
  brain keyed by that account's key is let go of whole, and where it deletes an organisation unit, the org brain
  keyed by its company and the unit is (`docs/boundary-api.md`, 「Removing an account's or a unit's
  brains」). A brain of another key is never touched, and the base never goes this way.

## The three tables

### Subjects

A subject is something a memory can be about: a person, a room, a code unit, a process, a document, a
place. It has no fixed shape.

- `id`, the brain's; `type`, the caller's word for what it is; `key`, the caller's identifier for it, unique
  within its brain and type; `description`, one short line; `createdAt`.
- **A subject is found by its key alone,** never by a name. A person's key is the account or sender id the
  caller already holds; a room's is the room's id. Because a name never finds or makes a subject, one person
  never splits into several subjects. A subject's names, nicknames and forms of address are memories of the
  reserved type `name` linked to it.
- **A person can have several keys,** such as one for each messenger account they write from. The subject keeps
  one as its own, and the others are joined to it (`docs/boundary-api.md`, 「Joining a person's keys」). Every
  lookup by key, whether it reads or writes, reaches the one subject under any of them, and the rule of an org
  brain that judges a person counts them as one.
- **A subject is an index the agent reads, not a link into another unit's data.** A memory about archive
  document 301 names a subject of type `document` and key `301`; the agent reads that and goes to the
  archive itself. The brain keeps no foreign reference.
- **A memory's grounds are subjects too.** What a memory rests on, the episode it came from, the document it
  was read in, the person who said it, is linked as a subject like anything else it is about. No column for
  evidence exists.
- **A concept subject** (type `concept`, keyed by a phrase's stems) is what older rows name their matter by;
  a learning names matters as nodes (「Nodes」).
- **Subjects carry no versions.** What changes about a subject is a memory about it.

### Nodes

A node is a memory row marked `node` that other memories are tied to: a `situation`, one broad frame such as
"someone asked for something", which names no person and no thing, or a `matter`, what it is about. People,
rooms and items are subjects, never nodes.

- **A node is found by its phrasings,** short ways of saying it in the languages it is spoken of in, its own
  words among them. Each is embedded apart.
- **A tie is many to many** and either `calls`, the node brings the memory to mind, or `ends`, its coming about
  ends what the memory says.
- **A new row takes over the ties** of the row it versions, merges or restores; a node's new version or a merge
  of nodes of one type takes the memories and the phrasings, the old words staying phrasings. A node with live
  memories tied to it is not closed.
- **A writer's words never make a second node beside a near one unasked:** the same words, or a matter's same
  stems, name the node that stands; near ones are answered back, and a new one is made where the writer says it
  is new. Near is judged against the nodes that stood before the write.
- **One node, keyed `node:always`,** holds what stands before every turn.
- **Nodes stay out of the reads** of memories: lists, tallies, types, likes, duplicates, recall lines and shared
  reading leave them out unless asked, and a shared reading carries no memory's ties.

### Moving memories onto nodes

The administrator's `nodes` command ties the memories that stand to nodes, never changing their words.

- **A proposal is a file, not a write:** the classifier names each brain's situations from the words of its
  untied instructions, then each untied memory's situations, matters, ending situations and people, the type of an
  older situation row, and which close pairs say the same. A line naming what was not offered is dropped, and a
  run cut off goes on from the file. A proposal holds memories' own words' fingerprints and new nodes' words.
- **A person is offered only where the words name them:** a name's letters inside another word, a path or an
  address name nobody, while a Korean honorific or particle may follow a name.
- **The agent itself is never offered:** in an agent's brain the person named as the brain or its agent key, and
  any person `--self` names.
- **A situation row judged a rule keeps its type,** and with it its place on every turn of its room; one judged
  a state or a fact takes that type, unless, asked apart, it holds a standing wish.
- **An instruction is tied only with a situation,** a matter alone taking the frame "a
  topic comes up"; with neither it stays as it stands.
- **An apply keeps what each memory was** in `node_moves`, skips a memory whose words changed, and
  merges through the ordinary merge, keeping one row's words. A rule or a situation row is never merged.
- **A run is undone whole:** merged rows stand again, the ties, subjects and types it wrote are removed, and its
  nodes are closed where nothing else is tied to them. A merge of two nodes gives each back its ties and
  phrasings. No row is deleted.
- **A tending ties the same way** (「Tending」), its proposal held in memory and no file written.

### Layers

A layer is a heading in the brain's table of contents: a topic, a category, a body of lore, a room's
rulebook. `id`, `name` (unique within the brain), `description`, `position`, `createdAt`.

- **One layer holds many memories; a memory stands in at most one layer.** A memory with no layer is
  unfiled and found through its subjects and its words alone. A version that moves a memory into another
  layer, or out of every layer, and names no position stands it after the last there.
- **Layers carry no versions** either.

### Memories

One row is one thing the agent remembers, in one version.

| Field | Means |
|---|---|
| `id` | the brain's |
| `key` | the caller's optional identifier, unique among the live rows of a brain; a re-injection of the same key supersedes the row that carries it |
| `type` | what the row is (「Types」) |
| `text` | the memory itself, as it is handed out |
| `layerId` | the layer it stands in, or null |
| `subjects` | the subjects it is about, any number |
| `status` | `active`, `pending`, `done`, `superseded`, `invalidated` or `retracted` (「Versions」) |
| `lineageId` | the id of the first version in this row's line; a first version's own id |
| `supersededBy` | the id of the version that replaced this one, or null |
| `supersedes` | the ids of the rows this version replaced, none for a first version |
| `supersededAt` | when this row stopped being current: the moment of the version, merge or move that closed it; null while it is current |
| `validFrom`, `validTo` | the span the memory holds for; `validTo` null while it holds |
| `importance` | the writer's weight at the time of writing, 1 to 10 |
| `useCount`, `lastUsedAt` | how often, and when last, it was used: handed out, reported used, confirmed or read explicitly (「Use」) |
| `lastConfirmedAt` | when the memory was last confirmed by a source apart from the reading |
| `actorName` | who wrote this version: the agent's session, a tool, a person at the screen |
| `labels` | the caller's own metadata, a map of strings |
| `locked` | in an org brain, whether a lower unit may not override its topic (「Org brains」); off in an agent's brain |
| `internalOnly` | in an org brain, whether it is kept from a room where someone outside the company sits; off in an agent's brain |
| `shared` | in an org brain, whether it is a memory about a person that may be known inside the organisation (「Org brains」); off in an agent's brain |
| `heldBy` | the key of the holder that left the row and may withdraw it alone (「What a holder leaves」); null for a row the brain's own writers wrote |
| `fixed` | whether the row may not be overwritten (「Versions」) |
| `createdAt` | when this version was written |

### Types

`type` is a word the writer writes freely. A few are reserved because code depends on their meaning;
every other value is whatever the writer called it, and the brain lists the types in use with the count of
live memories each, so a meaning does not split into two spellings; a type whose rows are all closed is no
longer in use, and its history is read by status.

No type is called `sheet`. A person's standing sheet is a rendering of their names and the facts about them
(「A person is a subject」), never a row, and a write that names `sheet` as its type is refused.

| Reserved type | Means |
|---|---|
| `episode` | what happened, as it was said; the raw material consolidation reads; never deleted |
| `fact` | a thing that is so, consolidated or stated outright |
| `rumor` | something told second-hand or inferred; handed out as "heard", never overriding a fact |
| `situation` | a rule for a situation: when, and what to do then. A node of this type is the frame itself (「Nodes」) |
| `matter` | a node naming what memories are about |
| `rule` | a rule granted in a room, linked to the room's subject |
| `name` | what a subject is called |
| `persona` | a piece of the agent's persona, rendered into its system prompt |
| `lore` | a piece of the agent's lore, read as reference |
| `knowledge` | a piece of reference knowledge |

## Versions

- **Every row is a version.** A new memory is its own first version: `lineageId` equals its id, `validFrom`
  is the moment it is written (or the moment the writer names), `validTo` is null.
- **A correction is a new row in the same lineage.** The old row's `supersededBy` names the new one, its `status`
  becomes `superseded`, its `validTo` the new row's `validFrom` and its `supersededAt` the moment the new row was
  written. The new row carries the lineage id and names the row it replaced in `supersedes`. A reading hands out
  the newest row of a lineage that is `active`, and says for a row whose predecessor was superseded in the last
  thirty days what the previous value was and until when.
- **A merge is one new row written over several.** Rows about the same thing, each a lineage of its own,
  are folded into one: the new row starts a lineage, and every merged row becomes `superseded` with its
  `supersededBy` naming the new row, its `validTo` the new row's `validFrom` and its `supersededAt` the moment
  of the merge. The new row takes the use of
  the most used among them and the earliest confirmation, so a reading does not forget what the pieces had
  earned. What past asks needed of the merged rows, or had no need of, is said of the new row, a row an ask
  needed not also passed over by it. Nothing is deleted: each merged row stays in its own lineage, pointing at
  the row that stands for it now.
- **A fact that stopped holding is invalidated:** `status` `invalidated`, `validTo` the moment it stopped.
  Nothing points at a replacement. A promise kept or an errand finished is `done`, with `validTo` the moment
  it was done and the text it ended on as a new version where the writer gives one. Whoever moves a row may
  say why, and the reason stays on the row it moved. A row moved to a closed status records the moment of the
  move as its `supersededAt`.
- **A statement the speaker takes back is retracted** ("I take that back", "no, I said it wrong"): `status`
  `retracted`, which means it was never so, where `invalidated` means it held and stopped. Its `validTo` is
  the moment of the retraction. Where the speaker says what they meant instead, the retraction writes that
  as a new version and the retracted row's `supersededBy` names it, so the new row's previous value is read as
  retracted rather than as a value that held until a date. A retracted row is not restored.
- **A row written later may hold an earlier span.** A write whose `validFrom` is earlier than the `validFrom`
  of the live row it would replace, the live row holding its key or the row a learning would close, does not
  replace it: the new row is written already superseded by the live row, its `validTo` the live row's
  `validFrom`, in the live row's lineage, with the reason `earlier-than-live`, and the live row stays
  current. Told in the wrong order, the past takes its place behind the present.
- **The past is read as it stood.** A reading as of a moment answers the rows that held then: those whose span
  covers it, `validFrom` at or before it and `validTo` after it, or, with no `validTo`, not closed before it by
  their `supersededAt`, whatever their status now; a retracted row never held and is never answered.
- **A closed lineage is restored by a new version,** never by reopening the closed row: the newest version of a
  `done` or `invalidated` lineage (never a `retracted` one) is followed by a new `active` version in the same
  lineage, its text the closed one's or the restorer's, and the closed row stays as it was, a record of the span
  it held for. A lineage that holds a live version already has nothing to restore.
- **A restored version carries nothing of the close.** What the close wrote, the reason the row was moved for,
  its `validTo` and its `supersededAt`, stays on the closed row, and the new version holds from the moment of the
  restoration with no reason. Its labels are the closed row's, or the restorer's where it names them, replacing
  them whole: the labels are the caller's (「Memories」), so a caller that records a close in labels of its own
  names the ones the restored version keeps, and the brain neither reads nor drops any of them itself.
- **`pending` is one thing only:** a memory waiting for a person's approval. The agent never parks a
  memory as `pending` because it has one source (「Writing」), and it does not offer common knowledge for
  approval either: what members bring to the shared knowledge the agent collects and keeps on its own, as a
  fact or a rumor by the rule below. A `pending` row is a proposal a person asked to be approved, or a live order
  held back. Either holds its key, is not handed out and is taken by no merge.
- **An order is held back with a reason and by a name.** A live `rule` or `situation` alone moves to `pending`,
  never a node (「Nodes」), a fixed row or a row a holder left; the move gives a reason, and the row keeps it with
  who moved it, `pendingBy`. A new version of the row keeps both, as does a restoration of one closed while held
  back, which is `pending` again. While held back the row stays a `rule` or a `situation` and takes no fix, and a
  learning of the source `owner` does not strengthen it, since the owner's word would be held back with it: it is
  learned anew, the held one under `replaces`. Only a person at the console approves it, and the approval clears both. A
  proposal is approved by whoever may move it.
- **A fixed row may not be overwritten.** A memory that must not change, such as a rule of a service's use,
  carries `fixed`, given as it is written or set on a live row later. No version, merge, status move but a
  pending row's approval, learning or brain file's row of its key changes or closes it, each refused whole. Any writer fixes a row, a head alone in an org brain. Lifting a fix is a
  person's act at the console, so no tool an agent writes with lifts it. Setting and lifting a fix change the
  flag where the row stands and write no version.
- **No row is deleted.** Letting a brain go, by its owner, is the one removal, and it removes the brain
  whole.
  Within a brain, hiding is a status.
- **Reading never changes a row's words or status.** A reading records a use (「Use」); only a contradiction, a
  confirmation, a correction or a person's act writes a version.

## Writing

The agent, reading a message in its turn, decides what the brain learns from it and writes it then, through
the brain's tools. It writes in two moments.

- **Episodes at once.** What was said that may matter later is kept as `episode` rows, each linked to its
  speakers and its room, with an `importance` the agent weighs from how surprising and how consequential it
  is. Episodes are the material consolidation reads and are never consolidated away.
- **The write judgement for every fact.** Before a fact is written, the agent asks the brain for the live
  memories of the same subjects most like it, at most ten, and judges the candidate as one of four: a
  duplicate (nothing is written; the existing row is confirmed, a use recorded and its `lastConfirmedAt`
  moved), a strengthening (a
  new version of the existing lineage with the fuller text), a contradiction (the old row is closed and the new
  one written, 「Versions」) or new (a first version). The judgement is the agent's; the brain applies it whole
  in one call, so a judgement is never half applied.
- **A single source is enough when it is the person's own word.** What someone says about themselves, and
  what the owner instructs, is written as a `fact` at once and closes the fact it contradicts, with no second
  source waited for. What is told about someone else, and what the agent infers, is written as a `rumor`:
  handed out as something heard, standing beside the facts and never closing one. A rumor becomes a fact when
  the person confirms it or a second source agrees. The brain holds this rule: a learning whose source is
  hearsay or inference is written as a rumor whatever it was called, and closes nothing.
- **A fact is one row.** What the agent learns about a person is written one thing to a row, each through
  the write judgement: in English, dated by its `validFrom` (the moment it began holding: the moment of the
  message it was read in, or the date the speaker names), linked to the person, and linked to a room only
  where it holds in that room alone. Where the writer knows when the memory is needed and what ends it, the
  same call ties it to the situations and matters that bring it to mind and the situations that end it
  (「Nodes」), its concepts being matters; a strengthening keeps the ties of each kind it names none of. Nothing gathers a person's facts into a row of
  its own; their sheet is rendered from these rows (「A person is a subject」).
- **Who is called what is read for a room at once,** from the `name` rows of its people: every person under the
  names words may call them by, with the rows saying how they are addressed, about no room or about that room.
  Names two persons share are answered for both.
- **A learning is tried as it is written.** It may name its session, for which the row written is marked as
  handed out, and a `probe`, the words a later turn needing the row is expected to say. The brain recalls by
  those words once the row stands, by stems and subjects and no vector, ending, using and counting nothing, and
  answers whether the row came up and at what place. A probe that fails is answered as failed beside the row
  written, never as a learning that failed.
- **A memory is written in English,** whatever language the room speaks; a short quotation in the original
  words stands only where the exact wording matters.
- **Who writes is recorded** on the version as `actorName`: the agent's session, the tool it used, or the
  person who changed it at the screen.

## Consolidation

Consolidation is the agent's pass outside any answer: it reads episodes not yet consolidated, together with
the live facts about the same subjects, and writes semantic facts, reflections and corrections from them. It
takes the episodes in the brain's priority order.

- **Three triggers, and no others:** the sum of the importance of a brain's unconsolidated episodes reaching the
  brain's threshold, a session being folded or handed off, and the agent's sleep, once a day (「Sleep」). There is
  no pass every N turns and no other periodic mode: the sleep is the one pass that comes by the clock, and it is
  its caller's clock, never the brain's.
- **The brain says when it is due:** every recall answers whether the importance threshold is reached, and so
  does a reading of the consolidation state alone, the same numbers reckoned the same way with nothing
  recorded, for a caller that wants to know without a recall; the agent consolidates in its turn when it is,
  at its fold, and in its sleep. The brain reads the unconsolidated
  episodes out in priority order and is told which it consolidated; it runs no pass of its own.
- **Priority is the expected value of consolidating an episode,** after Mattar and Daw's (2018) value of a
  memory backup: priority = gain × (1 + need), highest first, reckoned at the reading from what the brain
  holds and never stored, so no stored value changes.
  - **Gain** = importance × (1 + novelty). Novelty is one less the greatest share of the episode's stems
    (「Recall」) that a live row which is no episode and shares one of its subjects holds: the stems they
    share over the episode's stems. An episode whose words a fact of its subject already holds has novelty
    zero and gains its importance alone, however long the fact; an episode with no subject or no stem, or
    whose subjects no such row shares, has novelty one.
  - **The reading is bounded by the words index.** The rows a novelty is reckoned against are read once per
    subject for the whole reading, and only those holding at least one stem of an episode about that subject,
    which the words index finds; a row holding none of an episode's stems contains none of them, so the bound
    changes no novelty, and a subject linked to a great many rows costs only the rows that share its
    episodes' words.
  - **Need** is the sum over the episode's subjects of ln(1 + the use counts of the live rows about that
    subject added up) (「Use」): an episode about what the agent keeps using is needed more. An episode with
    no subject has need zero.
  - Equal priorities go by importance, highest first, then the older episode first.
- **A strong episode tags its neighbours** (retroactive tagging, after Dunsmoor and colleagues, 2015), in
  the order alone. An episode whose importance reaches `tag_importance` is a tag. Every other unconsolidated
  episode of one of the tag's rooms, that is linked to a subject of type `room` the tag is linked to, written
  within `same_session_ms` before or after the tag, that is not a tag itself and stands below it in priority
  order, is read out directly after the tag, in its own priority order, and names the tag. An episode two tags
  reach follows the one higher in the order; one standing above the tag keeps its place.
- **The reading shows its reasons:** each episode is answered with its priority, its gain, its need and the
  tag it follows, where one pulled it.
- **What the agent writes passes the write judgement** like any fact, through the same call.

## Sleep

A sleep is the agent's own pass over its brain once a day, at a quiet hour, outside every session: it
consolidates what is pending, folds duplicates together, closes what has ended and says what came of it. Its
caller starts it on its own clock and runs it on the agent's road; the brain runs nothing for it and answers it
only through the routes every caller reads (`docs/boundary-api.md`, 「Sleep」).

- **Whether a brain needs one** is read from the consolidation state asked with the moment of the brain's last
  sleep: the unconsolidated episodes, and how many rows were written after that moment. A brain with neither has
  nothing to sleep on, and its sleep is passed over.
- **It consolidates every pending episode,** as many readings of the unconsolidated episodes as it takes, each
  through the write judgement and marked consolidated as a turn's consolidation is, under the token budget its
  caller gives the run rather than a turn's cap.
- **It settles the owner's orders that contradict each other.** The brain answers the pairs that may
  (「Order conflict candidates」 below), and the agent reads them before the duplicates. Of two that contradict it
  holds the older back as `pending` (「Versions」), the reason naming the newer. Where the older is fixed, both stay
  as they are. Either way the owner is told, and the pair is settled as `told`; a pair that can both be kept is
  settled as `together`.
- **Its owner is told by a notice.** A sleep has no conversation and the brain calls no other unit, so before it
  holds an order back the agent writes a `rule` about the owner, of the source `inferred`: owed to every turn the
  owner speaks in (「Recall」), it is closed by the turn that tells them. An order whose owner and room are both
  unknown is not held back in a sleep.
- **The brain does not check that the owner was told.** It cannot know, so it takes a hold and a `told` with no
  notice written; telling the owner rests on the agent alone.
- **It folds duplicates together.** The brain answers the pairs of live rows that are candidates for one
  (「Duplicate candidates」 below); the agent judges each pair and writes what it judges through the writes that
  already stand: a merge of rows that say one thing, a new version where one says the other more fully, and for
  a contradiction the newer or the better grounded row kept and the other invalidated, but for two of the owner's
  orders, settled as above. A pair it judges distinct
  is set apart and is no candidate again. A brain whose caller asks for a tending first leaves the sleep the pairs the tending could
  not settle.
- **It closes what has ended,** never deleting: a live row of the types `state`, `followup` or `promise` whose
  thing the agent finds has ended is moved to `done`, with the moment it ended.
- **It says what came of it** in one row: a `reflection` labelled `sleep` with the date the sleep ran for, in
  English, naming what was learned, merged and closed. The newest such row is the brain's last sleep, the moment
  its next sleep counts new rows from, and the screen shows it (「The screen」).

### Duplicate candidates

- **A candidate is a pair of live rows about one subject,** both `active` and neither an `episode` nor a
  `persona`, that share at least one subject and stand close in meaning or in words: their vectors' cosine at
  `duplicate_similarity` or above, or their stems' Jaccard overlap at `duplicate_word_share` or above. A pair is
  answered once, whatever number of subjects they share, the older row first.
- **The rows of one subject are compared among themselves,** the newest `duplicate_rows_per_subject` of them
  where a subject holds more, so a subject linked to a great many rows bounds the work.
- **Each pair is answered with its reasons:** the subjects they share, the cosine where both rows hold a vector of
  the current model, and the word overlap. Pairs stand closest first, by the greater of the two, then by the older
  row's id.
- **A candidate is never a judgement.** Reading the candidates writes nothing; a pair of a fact and a name, or
  two facts saying opposite things, is the agent's to read.
- **A tending's verdicts stand in the list:** a pair it judged apart is answered no more, and one it left open
  is answered first, marked `open`, whatever subjects the two share.

### Order conflict candidates

- **A candidate is a pair of the owner's live orders about one person or room:** both `active`, of type `rule` or
  `situation` with the label `source` set to `owner`, neither a node nor a row a holder left, sharing at least one
  subject of type `person` or `room`.
- **The two are on one topic,** measured more loosely than a duplicate, since opposite orders seldom share their
  words: their vectors' cosine at `conflict_similarity` or above, or their stems' overlap at
  `conflict_word_share` or above. Where either holds no vector, sharing the subject is enough.
- **It is compared and ordered as a duplicate candidate is** (「Duplicate candidates」). The brain judges no pair
  itself.
- **Which was given first is read off the order's past.** Each order carries `givenAt`, when its first wording began
  to hold, and `wordings`, the first and the newest nine, across its versions and the rows merged into it; a row
  that is no `rule` or `situation`, a retracted row and one written behind a live one are left out. A wording's
  `at` is the date its writer gave and its `writtenAt` when the brain wrote it down, so a wording dated back
  shows as one. The one given first is `first`. Rewording an order moves neither its `givenAt` nor its place in
  the pair, and whether a wording changed what is asked is the agent's to read.
- **Its verdicts are its own.** A pair is settled as `together`, both can be kept, or `told`, they contradict and
  their owner was told, and is offered no more while neither order changes. A pair of duplicates judged apart is
  still a candidate here, and a settled pair may still be a duplicate candidate.
- **`told` is taken only of two live orders, one of them held back or fixed.** Of two orders both followed and free
  to be held back the whole call is refused, and the pair stays a candidate. A pair with an order that is live no
  more is refused as well, so the pair told of is the one that stands. The refusal names that order's status, and the
  row that follows it where one is recorded: after a version, a merge or a retraction with new words. An order closed
  by `replaces`, `done` or `invalidated` points at no successor, and none is named.
- **A pair told of comes back `reopened` once it changes:** as its held-back order is approved, a fix on either is
  lifted, or either is followed by a new row: a version, a change of its schedule among them, a merge, a
  restoration, a brain file's row of its key, a learning that names it under `replaces`, or its holder's declaration
  in other words. While one of the two is still
  held back it waits unlisted. Reopened pairs stand first and are answered whatever their closeness and their
  orders' source. An order closed and written again with nothing naming the closed one follows nothing, and its pair
  is not marked.
- **A pair settled as `together` whose order is worded anew is an ordinary candidate again,** and is held to what a
  candidate is: with an order of another source than `owner` it is listed no more.
- **A verdict stays in its brain.** A brain file carries none, so a pair settled in one brain is judged anew where
  its orders are read in.
- **Settled pairs are read by their verdict.** Asked with `together` or `told`, the brain answers the pairs settled
  so whose orders are both live. A pair told of whose fixed order kept both live is read there, so two live orders
  whose owner was told of them are always in one list or the other.
- **An order beside a new one is read more widely.** A sleep pairs the orders of the source `owner` alone; the orders
  answered beside one the owner has just given (「Rooms, people and rules」) are of any source. Both are compared by
  their text alone.

## Tending

A tending is the brain's own pass over one brain, run when a caller asks for it and at no other time: it ties
what stands untied, merges what says one thing, and checks that past asks still reach what they need. It asks
the configured chat model, so a service naming none, or no embedding model, refuses it.

- **One run of a brain goes at a time, behind the answer,** and repeats its three steps while a pass does
  something and leaves something. The state of the latest run is read at any time: whether it is going, its
  counts, what is left and its last failure. Each result is kept as it comes, so a run cut off is gone on with
  by the next ask.
- **Ties.** A live memory tied to no node is tied as 「Moving memories onto nodes」 ties one. An instruction
  (a rule, a situation row, a held row) is left on its road, a tie taking it off every turn; so are a sheet, a
  name, a persona piece and an episode. A row judged to take no node is not asked about again.
- **Merges.** Every row written since the last comparison is compared with every row, whatever their subjects,
  a pair close at `duplicate_similarity`, and every node with the nodes of its kind at `node_merge_similarity`.
  The model sorts each pair into the same, open (the same thing, told more fully, newer or otherwise) and
  apart. Only a pair judged the same, about the same persons and rooms with the same marks and conditions, is
  merged; else it is open. No rule, situation row, keyed row, fixed row or held row is compared. A verdict is
  kept and the pair is not asked again.
- **Reach.** The newest `check_asks` different asks not yet checked are each given every row they could need,
  gathered more widely than a turn's recall: every live row the words or nodes match, whatever its activation
  and past every scoring place; at most `check_nearest` places for the other rows a recall under no floor
  scores; the `check_nearest` nearest under each way of embedding the words; and what was handed. The model
  reads them twice in different companies; a row that was handed and neither reading needs is passed over.
  What both need is then put into one question, asked twice, the second time in reverse order: whether the words
  themselves show the exact situation the memory is about. A row both answers name, among the first of each as
  many as one answer hands over (the smallest of `recall_rows`, `read_rows_quiet` and `read_rows_busy`), is
  needed, and kept as verified; every other row the readings judged is needed no more. The ask is then asked
  again: a needed row it had not been handed that now stands among the rows a reading would judge while another
  ask waits, chosen as a reading chooses them, is mended, and one that does not is unreached.
- **One run is one run of moves:** its ties and merges are recorded as `tending-<id>` and are undone together.

## Use

The brain records how a memory is used. Nothing ends by itself. Disuse lowers a row's activation in recall, and
an old rumor nobody uses loses more of it.

- **Every use is recorded on the row:** a recall's hand-out, the agent's report of the rows it used, a
  confirmation, and an explicit read by key, subject, type or words, each a use at its moment. The row keeps
  how often it was used (`useCount`), when last (`lastUsedAt`), and the moments of its newest uses, at most
  `hit_times_kept` of them. A version carries the use of the version it follows.
- **Nothing ends a memory but an event.** Neither age nor disuse ends a memory or drops it from a reading: it
  ends only when a correction supersedes it, a merge folds it into another, or it is moved to `done`,
  `invalidated` or `retracted`. An ending come about is such a move, made by the agent, in a turn or in
  its sleep (「Sleep」); the brain never judges one itself.
- **Disuse can leave a row out of recall,** where its activation falls under the threshold (「Recall」). It stays
  a candidate of the next turn, which may point at it more strongly, and a use raises it at once.
- **An old rumor nobody uses fades further.** A live `rumor` neither used nor written within the last
  `rumor_fade_days` takes ln `rumor_fade_weight` onto its activation; a use lifts the fade at once. No other
  type fades.
- **The numbers are settings,** with placeholders until the owner's own conversation logs have fitted them:
  the importance threshold of consolidation, recall's length weighting (BM25's standard k1 and b), its walk's
  restart and bar, its activation's decay and threshold, its rerank's candidates and cliff, its selection's
  balance, the core's cap of facts per speaker, the share of a condition's words a turn holds before the
  condition matches, the token budget, the most use moments a row keeps, consolidation's tag importance and its
  window, the span of one session, a rumor's fade and its weight, and the closeness of a duplicate candidate in
  meaning and in words with the most rows of one subject compared, the closeness of an order conflict candidate
  in both, which the health leaves out, and the reading's rows, questions, characters,
  wait, asks at once and reuse. The brain reads them from its configuration and names each in its health answer.

## Recall

Recall is what a turn is handed. The caller sends the brain the turn: the room's subject, the subjects who
spoke, the words of the turn, what else the situation is about (`subjects`, such as its item and repository,
and `concepts`, phrases naming what is being done), the session's key and the moment it opened, and the budget.
The brain answers a block and a list of what it chose.

- **A brain is held in the process.** Its live rows and nodes are read whole as the service starts, before it
  answers; after that a recall and the clock read again only the rows the store's triggers noted as changed
  since the last look, whichever connection changed them.
- **A recall's commit waits for no disk** and wakes no reader of events and no embedder: it publishes nothing
  and writes nothing to embed.
- **A step of a turn under way** (`step`) is handed the searched part alone, less what its session was handed
  already: of the core only the instructions its words match are printed, and a row handed before is left out
  rather than marked, after the searched part's cut. A step that names a room searches no row that stands on
  every turn, its turn's opening having handed them; a step of no room had no opening, so it searches them as
  any other row.
- **Recall closes nothing.** No words end a memory. A row tied as ending to a node the turn matches, and handed
  out for another reason, carries a line saying it may have ended and is named in `ending`; whoever confirms it
  closes it.
- **Nodes are matched by meaning.** The turn's words are cut into pieces of at most 300 characters and the last
  four embedded with no instruction, apart from the words whole, so a long turn still matches. A node's score is
  the greatest cosine of a piece with one of its phrasings; a matter is matched too where the turn holds every
  stem of a phrasing. The score at `node_match` matches it for memories, at the lower `node_instruction` for
  instructions.
- **Where a node is matched, rows are grouped:** first by how many of three kinds the turn matched of them, the
  situation, the person or room, and the matter, item or repository, then by the steps from a match. A row
  sharing a matter with a matched row is a step from it, up to `node_hops`. The reranker and the selection
  reorder within a group only. A row about a person, a room or a matter none of which matched is not brought by
  its situation alone. With no node matched, the order is that below. Where the words have a vector, the
  groups order nothing and the score below does.
- **Instructions keep their road from before nodes:** what a holder left, `rule` rows and situation rows. Held
  rows stand, and the rest are searched and owed, by their words and subjects; a node they are tied
  to only adds a way to them, and a tie a move gave is no way to an instruction. A held row its holder declared on nodes attaches instead by those: always where
  tied to `node:always`, else where a node of its is matched at the lower score or could not be measured, and
  never outside the rooms it is tied to. A memory's ties say which of them a holder declared. `only` asks for the instructions alone or for everything else.
  The migration that dropped the condition columns made every situation row then standing a `rule`, a room's
  among them, which the turns of its room are owed.
- **A recall explains itself** where `explain` is asked, with `record` false alone: each row's matched nodes,
  named subjects and crossed matters with its steps, and the rows the budget left out. It writes nothing.

- **Words with a vector are answered by score.** The rows scored are at most `score_candidates`: of the
  `recall_nearest` nearest to the words in meaning, as many nearest any of their last pieces, and those a past
  ask close to this one needed, the first by their score without the reranker; where places are left, the most
  active of the others that words, nodes or the walk brought take them. The reranker, where named, scores all of
  them. A row's
  score is a constant and the sum of each signal under its weight: its cosine with the words, the reranker's
  score, whether it is about a speaker, bound to another room, of a named repository or of another one, its
  importance and its age, and what past asks like this one needed or had no need of; one set of weights holds
  where the reranker answered and another where it did not. Rows go in the order of the score, those at
  `recall_floor` or above and at most `recall_rows`, with no groups, cliff or selection for difference.
- **Past asks set how strong a row is for the words.** The vectors of each brain's `asks_kept` newest asks that
  were read are held in the process, those of the current model. An ask is as like a past one as the two most
  like pieces of their words. A row's need is how far past `past_floor` the most like past ask that needed it is
  like this one, times `past_scale`, and what it had no need of likewise; the score weighs both. A row needed by
  an ask at least `past_close` like this one is brought even where nothing else finds it. What was learned is
  kept by lineage, so a version keeps it; a merge gives it to the merged row's lineage, and taking a merge back
  gives it to the restored rows'. Beside them the vectors of each brain's `checks_kept` newest asks that hold
  verified rows are held. The one of those most like a turn, at `past_close` or above and the newest on a tie,
  brings its verified rows as needed at that likeness, and they are scored past `score_candidates`.
- **Words with no vector are answered by the order below,** the groups, the reranker's cliff and the selection.
- **An answer is followed by a reading,** where the configuration names a `[classifier]`, of an agent's own turn
  or step that has a vector, a session and is recorded; no answer waits for it. The rows the closest checked ask
  verified and after them the others first by score, `read_rows_quiet` of them where no other ask waits in line as the reading begins and `read_rows_busy` where
  one does, whether the floor cut them or not, those the answer did not rank being ranked first (`rank_turn`
  to an ask, one such ask at a time in the process), are put to the model in questions of `read_batch` rows
  asked at once, each row by its first `read_chars` characters, with the brain's name, the speaker's `name` memory and the
  words as a message or a step (`moment`; a step where unsaid). Each question is asked again once after a
  failure, `read_retry_ms` later, and each is waited for `read_wait_ms` at most; the rows of one that did not
  answer are neither needed nor passed over. An ask of the same words, subjects and `only` whose questions all
  answered within `read_reuse_ms` gives its result instead.
- **At most `reads_at_once` asks are read at once and the rest wait in line,** the newest read first. Past
  `reads_waiting` the oldest is given up, and one found to have waited over `read_keep_ms` is given up when its
  turn comes. The line is held in the process, so a restart loses it.
- **The ask is kept:** its words, subjects and session, the vectors of its words' pieces, and by lineage what it
  was handed, what was needed, what was passed over and what waits.
- **What the reading picked is handed at the session's next ask,** beyond what that answer carried: the live
  version of each row, after the rules owed and ahead of the found rows, marked `read`, out of the searched
  part's budget first. A row the session holds already is not handed; one an ask's `only` or budget left out
  waits on. A fold leaves nothing waiting. An explained recall reads its own rows, waits for them, answers them
  past its block and keeps nothing; it reads only where fewer than
  `reads_at_once` asks are being read, and waits `read_ms` at most.
- **Two parts within one budget** of about one and a half to two thousand tokens: the fixed core, the few
  memories that stand on every turn of that room (its situation rules, the head of the sheet of everyone who
  spoke, and what a holder left), and the searched part, chosen by activation. No line of the core runs past
  the budget, a marked one no more than another. The searched part keeps a share of the budget for itself,
  `searched_share`, a third where none is named: what it chooses runs within what the core and the owed rows
  left of the budget or within that share, whichever is more, so a block may run past the budget. Where the
  words have a vector, the searched part has the whole budget to itself, whatever the core and the owed rows
  spent.
- **No rule of the room stands in the core.** A room's rules reach a turn that names the room as what is owed
  to it (below), in the searched part.
- **The core carries the head of each speaker's sheet:** the first of their facts in the sheet's order
  (「Rooms, people and rules」), at most the core's cap per speaker, eight where the configuration names
  none. A person's sheet can hold hundreds of facts and a turn has room for a few; the rest of a speaker's
  facts reach a turn only through the searched part, scored and capped as any other row is. Their names are
  owed to the turn (below).
- **The core carries what a holder left:** each live held row of the brain that stands before every turn or
  attaches by its nodes (「What a holder leaves」), by
  holder and then by the key the holder gave it, ahead of the searched part and not among its candidates,
  so a turn is told what a live holder stands for whatever it says. The budget is no exception for these
  either: a line that would carry the block past it is left out like any other.
- **Cues.** A turn's cues are the subjects it names that stand in the brain, its room, its speakers and its
  `subjects`; its concepts, those its `concepts` key and every concept whose key's stems are all among the
  words' stems; and its words: lowercased, English stop words left out, each reduced to its Snowball stem. A memory's words,
  those of its text, are indexed the same way, so a turn's word reaches every
  memory holding a word of the same stem, and a stop word reaches none. A memory's stems below are these.
- **The searched part's candidates** are the live rows a cue reaches, about a subject the turn names or
  holding one of its stems, and the rows tied to a matched node.
  Where the words were found by meaning, a row only common stems reach is none: a stem held by more than three
  rows and more than `common_stem_share` of them, on a row not among the nearest. Nothing drops a candidate for
  its age or its disuse: where more rows match than the cap reads, the rows holding the heaviest cues, each cue weighing ln(N / fan_j), then importance.
- **Relevance** is how strongly the turn's cues point at a row, after ACT-R's spreading activation:

      relevance_i = Σ_j  W_j · (S − ln fan_j)

  over the cues j the row is linked to, where W_j = 1 / J for the J cues the turn carries, fan_j is the
  number of live memories of the brain linked to cue j, each counted once, and S = ln N, N being the number of
  live memories in the brain at the recall. Each matched cue so gives (1 / J) · ln(N / fan_j), its inverse
  document frequency, never below zero: a cue few memories share points at them strongly, one nearly every
  memory shares points at them hardly at all, and a row matching more of the turn's cues stands above one
  matching fewer of them. A cue's relevance goes one hop, from a cue to the memories linked to it; the walk
  below carries it further.
- **A stem weighs less in a long row,** after BM25's term weight with the term frequency taken as one
  (Robertson and Zaragoza 2009). A matched stem cue gives

      (1 / J) · ln(N / fan_j) · (k1 + 1) / (1 + k1 · (1 − b + b · len_i / avg_len))

  where len_i is the number of the row's stems and avg_len the mean of that number over the brain's live
  memories at the recall, k1 being `bm25_k1` and b `bm25_b`. A row of average length gives a stem its plain
  inverse document frequency; a long row, which holds many common stems by its length alone, gives each less,
  and a short one more, so a short precise row is not outranked by a long one that happens to hold more of the
  turn's common words. A matched subject cue gives (1 / J) · ln(N / fan_j) with no length term, a subject link
  being no word of the text.
- **Rows near in meaning join the candidates** (「Vectors」): the turn's words are embedded once, and the
  `recall_nearest` live rows of the searched types nearest to them by cosine are candidates beside the rows
  the cues reach, under no activation threshold.
- **A search that finds nothing is widened once.** Where neither the cues nor the vectors found a candidate,
  each of the turn's stems is widened to the brain's stems sharing its beginning: at least two characters for a
  stem holding a letter beyond ASCII and four for an ASCII one, and all of the shorter stem but at most its last
  two characters, the ending or particle its form adds. The search by cues then runs again with those stems as
  cues besides. A similar ask is widened the same way.
- **The brain is read once a recall.** Its live rows and their links are read whole and the candidates, the
  fans and the walk reckoned in memory; a row's stems, which only a new row changes, are
  kept in the process by the row's id. Only the rows taken are read from the database.
- **A walk reaches across shared subjects.** A row about two subjects links them, so the subject links are the
  brain's graph and no other edge is kept: two memories are as strongly connected as the rare subjects and
  concepts they share. Recall ranks the rows by personalized PageRank over that graph of live memories of the
  searched types and their subjects (as HippoRAG does), restarting at each step with the share `ppr_restart` at
  the turn's seeds: each subject cue some live row is about, weighed ln((N + 1) / fan); each row the cues
  reach, weighed by its relevance and ln((N + 1) / N), so that a cue every row holds still seeds; and each row
  near in meaning, weighed by its cosine times ln(N + 1). The walk is computed by local push (Andersen, Chung
  and Lang 2006): a node is expanded only while what waits at it is at least `ppr_epsilon` times its number of
  links, so the walk ends by itself and a subject very many rows share, a busy room, is left unexpanded.
- **Activation and threshold.** A row's activation is ACT-R's, the base level its uses give it and what the
  turn's walk gives it:

      A_i = ln Σ_k t_k^(−d) + ln(N · π_i)

  over the moments k the row was written and used, t_k their age in days and no less than one hour, d being
  `actr_decay`, and π_i the row's PageRank, so N · π_i is its share of the walk against an average row's; an old
  rumor nobody uses takes its fade besides (「Use」). The searched part holds the rows at `actr_threshold` or
  above, and no count of rows cuts it.
- **A reranker refines the searched part,** where the configuration names one. Of words with a vector it scores
  every row that is scored and cuts none: within the recall the first `rank_rows` by the score they have
  without it, `rank_turn` to an ask and one ask after another, so long as the time left is no shorter than the
  last ask took, one that fails ending them; a row not asked about goes by its unranked score. Of words with
  none, the first `rerank_candidates`
  rows of the order below are scored against the turn's words, each by its text, put
  in the order of their scores, and cut before the largest drop between two neighbouring scores, where that
  drop is at least `rerank_cliff`; the rows past the candidates are left out. An instruction on its old road
  that stands among the `rerank_candidates` most active rows matched nodes did not bring keeps a place among the
  candidates, and the rows of the order fill the places beside it. An owed row and the core are never
  ranked or cut by it. With no reranker named, no words, or an ask it refuses or does not answer within its
  wait, no row carries a score of its own, and the health answer counts the recalls ranked and those
  not.
- **The reranker is waited for within the recall's time:** its `timeout_ms`, or what is left of `recall_ms`
  less `answer_reserve_ms` where that is shorter, and it is not asked where less than 100 ms is so left. The ask
  names its wait to the gateway in `x-litellm-timeout`, in seconds. The words' vector is waited for no later
  than that moment either, past which the recall goes by words alone.
- **A turn's, a step's and a shared reading's answer leaves within `recall_ms`.** The answer is sent once it is
  recorded, or `answer_before_ms` before `recall_ms` where the record still runs, which then ends on its own.
  Where there is no answer `short_before_ms` before `recall_ms`, a short one is read beside it: of a turn the
  instructions that stand before every turn, the speakers' sheet heads and what is owed, of a step what is owed
  and not handed yet, of a shared reading nothing. It waits for no model and no held brain, records nothing and
  reports no consolidation due. At the deadline the recall's own answer is sent where it is ready, else the short
  one, else an empty block; once another has left, the recall rolls back what it had not committed, so no mark,
  use or waiting row is taken by an answer no one was given. A refused ask and a failing database are answered as
  failures. A probe and an explained ask are waited for as long as they take.
- **A failing reranker is paused** after 3 failed asks in a row, a failure counting only where the reranker
  refused it or left it unanswered for its `timeout_ms`, not where the recall's time cut it short, and where its
  ask was sent
  after the last one counted and an answer starting the count again. While paused no recall asks or waits; a
  task of its own asks the reranker a fixed question with one document every 2 seconds, and its first answer
  ends the pause. Its asks are not counted among the recalls ranked or not.
- **The health answer says how recall went** over the turns' and steps' recalls that ended in the last quarter
  hour; a probe and a refused ask are not counted, and one whose caller left before its answer is counted as
  cut, with the time up to then. Beside them it counts the readings that ended in that time, `read` and
  `unread`. Its `state` is the first of these that holds, and `well` where none does or
  fewer than five ended: `late`, more than a fifth ran past `recall_ms` or were answered short; `unranked`, the reranker ranked none
  of the rows of more than half of those that had rows for it; `words-only`, more than half of those to search
  by meaning searched by words alone. A brain naming no reranker is never `unranked`, and one naming no
  embedding model never `words-only`.
- **Each of those recalls, and each shared one, leaves its times** once it is answered or left: its whole and
  stage times, the rows the reranker was to rank and did, whether it searched by meaning and how it ended, with
  no words of the ask. They are kept `recall_times_days`.
- **What is owed always stands.** Every live `followup`, `promise`, `check` and `state` row about an `item`
  subject the turn names, and every live `rule` about a `room` or `person` subject it names, its room and its
  speakers among them, and every live `name` about a `person` subject it names, is handed out first in the
  searched part, whatever its activation, the budget and the selection say. A rule or a name about a room is
  owed only to a turn that names one of its rooms, so what a person was granted or is called in one room is not
  owed in another.
- **The order** of the searched part, of words with no vector, is activation, highest first; between equal
  ones importance, highest first; then the latest use, a row never used after the used ones.
- **Selection of words with no vector is Maximal Marginal Relevance** (Carbonell and Goldstein 1998) over
  that order, the activation standing where the relevance stands in it. The next row is the candidate that
  maximises
  λ · R_i − (1 − λ) · max_j Sim(i, j) over the rows already in the block, the core's and the owed among them,
  where Sim is the Jaccard overlap of the two rows' stem sets and λ is `mmr_lambda`; equal values go by the
  order. Where the rows were reranked, the order is the scores' and the reranker's score stands where the
  activation does. R_i is that value rescaled to 0 to 1 between the least and the greatest of the candidates,
  for this arithmetic alone, so the two terms stand on one scale; where every candidate's is the same, R_i is
  one. A line that would carry the chosen rows past their room, what is left of the budget or the searched
  part's share of it, is passed over, and the selection runs until the candidates are spent, so a near-double
  of a row in the block comes late and is the first the room leaves out.
- **Only live rows, with their span.** A row goes out with the dates it holds for, since its `validFrom` and,
  where it has one, until its `validTo`; a row whose predecessor was superseded lately goes out with one line
  saying what the previous value was and until when, or that the previous value was retracted.
- **What this session already knows is left out.** A memory written after the session opened is not handed
  back to that session: the session saw the conversation it came from. Once the session is folded or handed
  off, the row may attach again.
- **A memory handed out once to a session is marked, not repeated,** while its version is unchanged: the
  brain keeps, per session key, which versions it has handed out, answers the mark in place of the text, and
  clears the marks when the caller reports the fold.
- **A `rumor` is handed out as heard,** marked so in the block. A `pending` row is never handed out.
- **Every hand-out is a use** of the rows chosen, which the brain records itself.

The caller that selects a turn's reference asks recall and decides what of it the turn is handed; the block
is the brain's offer, the caller's is the last word.

## Vectors

A memory is also searched by its meaning, as a vector its text is embedded into, beside its words.

- **The engine is the platform's embedding model** behind its LLM gateway, asked over the OpenAI-shaped
  embeddings route at the address the configuration names, with the bearer key its key file holds, under the
  model name it names (`[embedding]`). Where the configuration names none, nothing is embedded and every search
  is by words alone.
- **What is embedded:** a row's text as it stands;
  a query's words after an instruction, `Instruct:` and `Query:`: `query_instruction` for a search and
  `recall_instruction` for a recall, either of which the configuration may leave empty.
- **Cut short of the engine's context:** a text is cut where a conservative count reaches `max_tokens`, held
  under the engine's context: a CJK or Hangul character counts as a token, any other three characters as one.
  The count is the brain's own and never asks the engine, so it holds whatever context the engine is started
  with.
- **A text the engine refuses does not hold the rest back.** Where the gateway refuses a batch as too large,
  its texts are embedded one by one; a text still refused is tried again cut to half as many tokens, down to
  64, and one refused even then is recorded as one the model does not embed, counted in the health answer and
  passed over until the model changes, where the gateway takes a text of two letters; where it refuses that too,
  the gateway refuses every ask, and nothing is recorded.
- **The gateway's answer that it does not know the model is no refusal of a text:** where it says the name the
  configuration gives is not one it holds, the brain holds that as a standing state instead of cutting the text,
  and stops asking for vectors. While the state stands every search goes by words alone and asks the gateway
  nothing, the embedder looks again after `unknown_model_pause_ms`, doubled for each answer that still does not
  know the model up to `unknown_model_pause_most_ms`, and a write wakes it to no ask at all. The journal says once
  that search is by words alone and why, naming the model and the gateway's address, and says again when the
  state ends: the first answer carrying vectors ends it, so a model registered later needs no restart. The
  health answer names what the brain searches by now, and carries the gateway's own reason while it searches by
  words alone.
- **Every write is embedded after it:** a new row or version wakes the brain's embedder, which embeds the live
  rows lacking a vector of the current model in batches, the configuration's batch at a time, and keeps each
  vector beside its row. While the gateway refuses or does not answer, it tries again after `retry_pause_ms`. A
  row with no vector yet is searched by its words alone. At start, once the vectors are read in, the embedder
  fills every live row lacking one; `bmo-brain embed` does the same once and ends.
- **The vectors are searched in the process:** the vectors of the current model are read into memory at start
  and kept as the embedder stores them; a query is compared with every vector of its brain by cosine, and a
  row found no longer live is let go of. Nearest-neighbour search inside the database may take its place.
- **A model is one space:** a vector is kept under the model that made it, and a search reads only the current
  model's. A change of model leaves the new model's vectors empty until the embedder has filled every live row,
  and the other models' vectors are deleted once it has.
- **A query is embedded once an ask:** a recall's turn words, a similar ask's text, a memory list's words, cut
  as a row's text is, the instruction counted in. Where the gateway gives no vectors, the ask is answered by
  words alone and counted among the asks that searched by words alone, and counted as skipped besides where it
  did not answer at all; where it answers that it does not know the model, the search asks it nothing further
  while that state stands. The health answer carries how many asks used vectors, how many words alone, how many
  were skipped, and whether the gateway knows the model it names.
- **A query's vector is waited for at most `query_timeout_ms`,** the ask naming that wait to the gateway in
  `x-litellm-timeout`; past it the ask is answered by words alone and counted as skipped. A recall embeds its
  words while it reads the brain.

## What the brain counts

The brain counts how often a search by words finds nothing, so whether a search by meaning is worth adding is
judged on the brain's own record.

- **An ask by words is a recall** (the turn's words, where it records uses), **a similar ask** (the
  candidate's text) **or an explicit read by words** (a memory list by `q`, its first page, recording uses).
  Each one counts as an ask of its brain, and one that answers no row counts as a miss too, a recall's
  searched part and a similar ask only once the widened search (「Recall」) found nothing either; an ask with no
  words at all counts as neither.
- **A miss is kept as a row of its brain:** the moment, the words as asked, the stems they became
  (「Recall」), and which ask it was. A brain keeps its newest misses, at most `misses_kept` of them; the counts
  of asks and misses are kept whole.
- **The record is read:** the misses are listed newest first, and the health answer carries each brain's asks
  and misses. A search is widened before its miss is kept, never by a kept miss later.

## Persona and lore

- **The persona is memories of type `persona`,** each a piece in a layer, ordered by layer position and
  then by position within the layer. The brain renders a persona on demand as one text, the pieces in that
  fixed order, nothing added that changes between calls: no date, no counter, no hit. The rendering is the
  same bytes until a persona piece is actually changed, and a change is a new version like any other.
- **Placeholders stay placeholders.** A persona piece may carry a placeholder for a value the deployment
  supplies; the brain renders it as it stands, and the caller that builds the prompt fills it.
- **The persona is short and goes into the system prompt; the lore does not.** The persona already reflects
  the lore as far as a prompt should, so the rendering stays a few pieces. The lore is memories of type
  `lore`: the index is layers, the people and places are subjects, and each piece is a row. A turn gets the
  lore it needs the way it gets any reference: the gate's Laya reads the brain's table of contents, the
  layers, picks the pieces for the turn, and the gate serves them; nothing of the lore stands in the prompt.
- **Each agent's persona is in its own brain.** The brain knows no persona repository: a persona reaches a
  brain by injection and leaves it by export.

## Export and injection

- **The brain file** is a brain, or part of one, as a SQLite database holding the three tables and the
  memory-subject links in the brain's own shape, the ties to nodes and the nodes' phrasings, each memory with its marks (「Org brains」), with the ids
  local to the file. It carries the version of the shape it was written in. A row carries its `fixed` flag into
  whichever brain reads it, and a row of a file older than the flag is not fixed. A row carries its reason and who
  held it back as well, so an order held back is still held back where it is read in. Read into an agent's brain, a
  row's marks are left off; read into an org brain from a file older than the marks, a row is internal-only,
  not locked and not shared, as a write that names none is, and a file older than the `shared` mark reads its
  rows unshared.
- **Export** writes a brain file from a brain: the whole brain, or the layers named, with the subjects and
  the live rows those layers hold, and the nodes they are tied to. A row's schedule goes with it; a rule near a
  memory the file does not carry is left out.
- **Injection** reads a brain file into a brain it names. It overwrites nothing: a row whose `key` matches a
  live row supersedes it as a new version, a subject found by its type and key is reused, a layer found by
  its name is reused, a node found by its words is reused, and the rest are added. The brain does not ask where the file came from.
- **A brain file neither revives an order held back nor holds a live row back.** A pending row whose key a live row
  of the brain holds is passed over, and the live row stands as it was. A row over one the brain holds back is a
  version of it, held back as the brain held it, and one held back in the file over a proposal is held back. A row
  read in held back is not fixed, and one that is no `rule` or `situation` is passed over, so an order held back
  stays an order. The answer counts the rows passed over.
- **A row in the words of an order held back is passed over** where it would stand unheld, as one in a file written
  before the hold: its text and subjects are those the order has, had in an earlier version, or had in a row merged
  into it, and the two are called alike. They are where a situation that calls one, or a condition in words of one, is
  said as such a situation or condition of the other is. They are too where neither is tied to such a situation and at
  least one holds no condition: a row keeps the condition it held before its ties, while a file written since carries
  none, so a brain's own file still says the row it was written from. The situation of every turn and a tie a move
  gave count as none. Two different conditions, or a situation against none, make two orders. Whitespace is evened out
  on both sides, and a `rule` and a `situation` count as one type. Another word, punctuation mark or subject, or other
  situations alone, makes it another order, and it is read in.
- **A live row that says the same as an order held back is still changed by its key's row in a file,** such as in its
  layer or in what ends it, since that revives nothing. A row that said something else and would take the
  held-back words is passed over and stands as it was. A live row of the same words with neither a situation nor a
  condition still takes its key's row from a file that carries a condition, and so may take the situation of the order
  held back: its words were live before, and nothing that was not live becomes so.
- **A promise near a row passed over stands near what says the same.** That is the live row of its key where it says
  the same words, else the order held back that says them once the file is read in, so one the file words into them
  counts and one it words out of them does not. It never stands near a row that says something else, whatever its key
  and whatever that row said in an earlier version.
  Where no row says the same, that rule is left out, and the schedule with it where nothing else is left of it.
- **A live promise a row of the file is written over keeps its own schedule** where the file's would move it off what it
  stands near here: where a rule of the file's is left out, or comes to stand near a row the promise is not near yet
  that stands elsewhere. A row stands elsewhere where it waits for approval, where it says the same as a row passed
  over that no live row of its key says, or where a rule of its own in the file is left out or is near such a row,
  however many stand between and whether this reading of the file added them or an earlier one. A promise near such a
  row already keeps its schedule where the file's would also take it off a live row, and any promise does where a rule
  would, by what the brain's rows lean on now, lead back to it. So a promise near a live order, with a key or without,
  is not moved near one held back, however often the file is read. The schedule is kept whole: no change of it in the
  file is taken, in another rule either, and where nothing else of the row differs the answer counts it nowhere. None
  of these refuses the file. A circle of promises the file itself holds does.
- **Else the file's schedule is taken** and the answer counts the row: by a promise that has none here, with the rules
  that are left, and by one near the held back order already. An order the file holds back without a key goes in as
  another copy at each reading, so a promise near an earlier copy keeps its schedule.
- **A row of a file older than the schedules** leaves the schedule of the live row it supersedes as it was.
- **A brain file never carries what a holder left.** Export writes a brain's own rows and leaves the held
  ones out, and a file is read as holding none: a row written over a live held row's key would supersede it,
  and the injection is refused whole instead (「What a holder leaves」). What a holder stands for comes back
  from its declaration, in every agent's brain at once, and not from a file that stands in one.
- **Keeping a content repository's backup current** is the owner's act, or an agent's at the owner's word:
  export the layers, put the file in the repository. The brain never reads a repository.

## Rooms, people and rules

- **A room is a subject** of type `room`, keyed by the room's id. What an agent knows about a room is
  memories
  linked to it.
- **A room's number can change,** and the brain then renames the room wherever it is named by number, in every brain
  at once (`docs/boundary-api.md`, 「Moving a room」): its subject's key, and the labels of memories that name the
  room, the room's path or one of its messages. It is the one act that changes rows where they stand and that reads
  a label's meaning, since the room is the same room and no memory's words changed. A person keyed by the same
  number is another subject and is left alone.
- **A room's rules are memories of type `rule`** linked to the room's subject, each with its `key` the
  caller's rule id and its grantee among its subjects. Revoking a rule invalidates it. A turn that names the
  room is owed its rules (「Recall」).
- **An order of the owner's is answered with the orders beside it.** A learning from the owner that writes a live
  `rule` or `situation` answers the live orders on its topic (「Order conflict candidates」) about the same person
  or room, whoever gave them, so the agent sees at once what the new one may overturn. They are read once the
  row stands, so failing to read them never undoes it.
- **A person is a subject** of type `person`, keyed by the id the caller knows them by. What is known about
  them is rows linked to them, a fact one row each, and a fact that holds only in one room is linked to that
  room as well.
- **The caller says which keys are one person's,** since the brain asks no unit about people. A join merges their
  subjects in every brain that holds one of them, as a room's move merges two rooms, and makes none in a brain
  that holds none. A join is not undone.
- **A person's sheet is rendered, never stored.** Their sheet is their live `name` and `fact` rows that are
  about no room; their sheet in a room is those together with the live names and facts linked to them and to
  that room. The rendering puts the names first, those linked to the room ahead of those about no room, and
  the facts after them. Within each of those groups the rows go by importance, highest first, and among
  equal importance newest first: by `validFrom`, latest first, then by the moment last confirmed, latest first
  and a row never confirmed after the confirmed ones, then by id, highest first. A name is one line carrying
  the row's id and the mark `name`, a fact one line carrying the row's id and the date it holds from, and the
  rendering adds nothing that changes between calls, so the same rows give the same bytes, as the persona's
  rendering does. The rendering is the whole sheet; a reader may ask for its head alone, every name and the
  first facts, in the same order, so a head never leaves out what a person is called. A change to a sheet is
  a change to a name or a fact: a new version, a closed row or a new row.
- **What a user said in one room stays in that room's memories** unless it is theirs: the reading narrows
  by the room's subject, and the one carry-over, a user's own words into their private room, is the caller's
  to ask for by naming both rooms.

## Org brains

An org brain holds what every agent serving a member of one unit of an organisation shares, the unit being a
company, a division, a team or a part: what the company does, its working hours, a team's own hours, the day
a team's weekly report is due, where site photographs are kept. It is a brain like any other, with the same
three tables, versions and reads; what differs is stated here.

- **Keyed by the company and the unit.** An org brain is made with the kind `org`, its `accountKey` the
  company's key and its `agentKey` the unit's, both as the caller gives them. The brain does not know the
  organisation: which unit stands under which, and who belongs where, is the caller's, which names a member's
  units in order when it reads for them.
- **A person only as the organisation may know them.** An org brain holds what holds for its whole unit, and
  of one person only what may be known of them across the organisation: their role, the duties they carry, how
  they prefer to be reached. Such a memory links the person's subject, of type `person` and keyed by the
  caller's id of them, and carries the mark `shared`. The brain holds this by its shape: a memory of an org
  brain that links a subject of type `person` without the mark, a memory marked `shared` that links no person,
  and a brain file holding either are refused whole. A subject of type `person` may stand in an org brain, as
  a subject holds no fact.
- **What stays personal.** A person's circumstances, their health, what they said in a conversation of their
  own and any evaluation of them stay in agents' brains. Whether a sentence speaks of such a thing is the
  writer's judgement, since the brain reads no meaning in the words; the mark and the writer's standing are
  what it holds. Nothing of an agent's brain is carried into an org brain by the brain or by an agent of its
  own accord: a head of the unit or the person themself writes it there.
- **One company's people alone.** An org brain is keyed by its company, and a caller names in it only people of
  that company, so nothing known of a person reaches another company's agents.
- **A topic is what an org memory overrides by.** A memory that stands for its unit on a matter links a subject of
  type `topic`, keyed by the caller's word for the matter (`working-hours`, `industry`). Where two units on a
  member's path hold the same topic, the nearer one's stands: a team's working hours stand in place of the
  company's for the team's members. A memory with no topic does not stand for anyone; a caller reads it as any
  memory is read, by its words, its layer or its subjects, and tells by its brain which unit it is from.
- **Three marks, each on the version.** `locked`: no lower unit overrides its topic, which is answered from the
  farthest unit on the path holding a locked memory of it, whatever a nearer unit holds (a security rule, a
  company policy). `internalOnly`: it is kept from a room where someone outside the company sits; it is on
  where the writer does not say. `shared`: it is a memory about a person that may be known inside the
  organisation; it is off where the writer does not say. A new version, the words a move to `done` ends on and
  the version a retraction writes carry the marks of the version they follow where the writer gives none; a
  merge sets a mark where any merged row carries it; a restoration takes the closed row's. An agent's brain
  takes no mark: its rows carry all three off, and a write that sets one there is refused.
- **What stands for a member.** A caller reading for a member names the org brains of the member's units in
  order, the farthest first: the units where the member holds a second post, then the company, then each unit
  under it down to the member's own, so the member's own path wins a topic over a second post. For each topic
  any of them holds, the brain answers the standing memories of the one unit that holds it: the farthest
  holding a locked one of the topic, else the nearest holding one. A standing memory is an `active` row
  linked to a topic that is neither a `rumor` nor an `episode`, so a proposal never stands. Read for a room
  where someone outside the company sits, the internal-only rows are left out after each topic's unit is
  decided, so a rule kept inside is never replaced by a farther unit's. The answer goes by unit, the farthest
  first, then by topic, and records no use; the caller decides what of it a turn carries.
- **Who writes is the caller's check, and a member's word is a proposal.** The brain asks no unit who writes, so before
  each write into an org brain its caller asks the service that keeps the organisation whether the writer
  heads the unit (acting heads among them) or holds the unit's grant to write org memory, or is the person the
  memory is about, and names the outcome on the write as its standing, `head`, `person` or `member`. A head's
  write is applied as in any brain, so a head's own word is a fact at once, as the owner's is. The person's own
  standing is a head's for a write whose memory is `shared` and about one person alone, the one the caller
  checked, and a member's for any other, so a person sets down what the organisation may know of them and
  nothing else. A member's write, and a write that names no standing, is a proposal: a first version or a
  learning is written as a `rumor` whatever type it names, closes nothing and versions nothing, and any other
  write of a member, a version, a merge, a move or a restoration, is refused. A head accepts a proposal by
  writing a version of it, or a learning that strengthens it, under a type that is no `rumor`, and declines it
  by moving it to `invalidated`. An agent's brain reads no standing.
- **The brain whole is an administrative act.** Making an org brain, letting it go and injecting a brain file
  into it take no standing, as they take none for an agent's brain; its subjects and layers, which hold no
  fact, are written as an agent brain's are.

## The base

The base is what holds for any agent anywhere: a general tip, a check worth running every time, a piece of
reference knowledge bound to no one deployment, machine, person or room. It is the farthest link of the shared
layers, above every company, and it is an org brain like any other, with no store of its own.

- **Keyed by the platform.** The base is the org brain whose `accountKey` and `agentKey` are both `platform`.
  No company or unit is keyed so, since a caller keys a company and a unit by their numbers. One base stands at
  most, as one pair of keys names at most one brain.
- **Read as the farthest unit.** A caller reading what stands for a member names the base first among the org
  brains, ahead of the member's farthest unit, so a nearer unit's word on a topic stands in place of the base's
  and a topic the base locks stands over every unit's (「Org brains」). Its memories with no topic are read as
  any org memory's are, by their words and their subjects.
- **Written by the platform's administrator alone.** Every write into it carries the standing `head`, which its
  caller gives only to the platform's administrator, and its first versions come from a review (「Raising a
  memory to the base」). It holds no memory about a person, and none of its memories is internal-only: it is
  no company's, so it keeps nothing from a room.
- **The base holds what its sources do not lose.** A memory raised into the base is a new row there, its
  source's brain and memory named in its labels, and the source stays as it was in its own brain. A caller
  reading the base for the brain a memory was raised from leaves that memory out, since the agent already
  holds its source.

## What a holder leaves

A holder is a caller that leaves standing instructions in the brains of a deployment: a service live on the
machine declares what an agent working there must know about it and how it is used, and asks that neither the
agent nor a person at a screen take it away. The brain knows nothing of what a holder is: it keeps a key the
caller gives, reads nothing in it, and lets that key alone, and nothing else, end what was left.

- **One key, one standing set.** A memory may carry `heldBy`, the holder's key; such a row is a *held* row.
  A row with no key there was written by an agent or a person and is the brain's own, changed as 「Versions」
  states. The mark is not a fourth org mark: a held row carries none of `locked`, `internalOnly` and
  `shared`, in an org brain as in an agent's.
- **A declaration is the only way one is written,** and a holder writes its whole set in one call. The call
  makes what stands for that key stand as declared: a declared row that already stands as declared is left
  where it is, one that does not stand is written, and a live row of that key the call no longer carries, or
  that stands with other words, is closed. The answer counts what came to be, and the same call over a set
  that already stands writes and closes nothing. A declaration is refused where no agent's brain stands to
  hold it.
- **It stands in the brains its reach names, every agent's brain where it names none.** A declaration may
  name its reach, `within`, by the keys the caller gives, which the brain reads as keys and nothing more: an
  account's key, and the set stands in each brain of the kind `agent` that account owns; or an org brain's
  company and unit keys, and the set stands in that one org brain, which every member's reading takes in
  (「The layers a reading takes」). A declaration naming none writes its rows into each brain of the kind
  `agent`. The brain keeps each holder's reach with its key, and a declaration naming another reach moves the
  set: what stands in a brain the new reach leaves out is closed. A brain made later is given the held rows of
  every holder whose reach takes it in, so an agent arriving after a holder declared knows what the holder left,
  and a person's agent made later knows what was left for that person. Each brain holds its own row of a declared set, found by the key the holder
  gave it; the copies are read, used and closed together by the holder's acts, and never apart.
- **Nobody changes a held row while it stands.** A version, a merge naming one, a status move, a
  restoration of its lineage, a learning that strengthens or replaces it and an injection that would stand a
  row over its key all reach a held row and are refused, the sentence naming the holder. Its words, its type, its subjects,
  its conditions and its importance are the holder's, not the agent's whose brain holds them, not a person's
  at the screen, not another holder's. What a held row is used for is recorded like any other row's: a
  hand-out and a confirmation change nothing.
- **A withdrawal is the other act that ends one,** the act that takes a holder's words out of the
  deployment: it names the holder's key and closes every live row of that key in every brain, `invalidated`
  with the reason `holder-withdrawn`, and touches no other row. It answers what it closed and is the same
  again where nothing stands. Nothing is deleted: a closed held row stays readable in its lineage, and the
  holder's next declaration begins a new one.
- **A skill is a held row like any other.** How a thing is used is the words its holder declares, beside the
  row that says when to reach for them. The type, the key, the conditions and the length are the holder's;
  the brain hands them out, keeps them from change and withdraws them exactly as it does a one-line rule.
  Where a holder's instructions are long, the row carried into a turn says when to read the whole of them,
  and the whole stands in the same brain under the same key.
- **A declaration ties its rows to nodes** where a row names `situations`, `matters` or `always`, each node
  found by the holder's words or made; a row naming none keeps the ties it has. A rewritten row keeps what the
  brain's own writers tied, and a brain made later is given the declared ties alone, never another brain's.
- **They stand on every turn** unless tied to nodes other than `node:always`, which attach them when matched
  (「Recall」), and a step of no room searches them instead. A recall carries them in its core, ahead of the
  searched part and kept within the block's budget as every core line is (「Recall」). A caller that reads a brain directly
  lists what is held with the same reads that list any memory, by `held` where it wants the held rows or the
  brain's own alone: a held row is a memory, read, counted and used as one (「Memories」). The
  situation a held row says when it is needed is words for the agent that reads them; the brain never reads
  them itself.
- **What a holder leaves is not the base's.** The base is what agents learned and an administrator raised
  (「The base」); what a holder leaves is declared whole, stands wherever an agent's brain stands, and goes
  when its holder withdraws it. The mark tells the two apart, and no reading or route treats one as the
  other.

## The layers a reading takes

A reading for an agent stands in three layers, the nearest first: the agent's own brain, the org brains of the
units the person it serves belongs to, the nearest unit first, and the base. Where two layers hold a memory of
one topic, the nearer one's stands, and a topic locked above is not overridden below (「Org brains」). The
brains of the agents it is paired with are no layer: they are read beside its own (「Shared reading」).

- **Whether a layer is read is the delegation chain's** (bmo-web's `docs/accounts.md`, 「The delegation
  chain」), on two kinds the brain's deployment declares under the unit name `brain`:

| Kind | What it says | Shape and mode | Default | Levels and writers |
|---|---|---|---|---|
| `brain.global` | whether the base is read for the people under a link | a flag, `narrowing`, with rules | read | the platform and units; `manage` |
| `brain.organisation` | whether the org brains are read for the people under a link | a flag, `narrowing`, with rules | read | the platform and units; `manage` |

  Each narrows, so a company that turns the base off turns it off for every unit under it, and no unit below
  turns it on again; a unit may turn it off for itself alone.
- **The caller resolves them, never the brain.** The brain does not ask; the caller that selects a turn's
  reference or hands a session its brain tools asks the chain for the person the agent serves, as it acts, and
  names only the layers the chain leaves on. An agent's own brain is always read.
- **The declaration** is `bmo-brain --config <file> chain declare` (`docs/boundary-api.md`, 「Configuration」), a
  step of the deployment, so the kinds stand before any caller asks them.

## Shared reading

Two agents paired to share read each other's brain; the pairing is the caller's, who names the brain read, and
the brain decides what of it is handed. Nothing is merged or copied, and each agent writes its own brain alone.

- **What is handed** is a live row no holder left, of any type but `persona`, `lore`, `episode`, `reflection`,
  `promise`, `followup` and `rule`: who an agent is, what it lived through and what was granted to or owed by it
  stay its own.
- **A row bound to a room stays in that room.** A row is bound by a `room` subject or by a label holding a
  room's number (`room`, `chat_id`, `path`, `scope`). It is handed only to a reading in that room, and a row
  that names a second room to none; a reading in no room is handed the rows bound to none.
- **The routes are its own** (`docs/boundary-api.md`, 「Shared reading」): a list, the likes of a candidate and a
  recall. The recall is the searched part alone, with no core, nothing owed, no replaced value and no ending
  named, and the session's opening hides nothing, the reader having written none of it.
- **The brain read keeps no trace:** no use of a row, no ask or miss counted. What a session was handed is
  marked under the reader's brain, whose fold clears it.

## Raising a memory to the base

The base is filled from what agents have already learned, one memory at a time and never on its own: an
administrator reviews each candidate and decides it.

- **The candidates come from one source brain** the administrator names, and are its live `tip`, `check` and
  `knowledge` memories. Every other type stands apart from the start: a person, a room, a conversation, an
  episode and a persona piece are never candidates.
- **Filtered by subject first.** A memory about a subject of type `person` or `room` is passed over, and so is
  one about any other subject type, or any subject key beginning with a word, the command is told to pass over:
  the caller's words for a repository, a machine or its own operation. A memory a candidate already stands for
  in the base, under any status, is passed over too.
- **Then judged by a model:** each memory left is asked of the chat model the configuration names (`[classifier]`)
  whether it fits any agent of any organisation, as one question with the memory's words and its recall
  condition, and a yes makes it a candidate. A model that does not answer leaves the memory for a later run.
- **A candidate is a `pending` row of the base:** the memory's type, words, conditions, importance and kept
  subjects, labelled with its source's brain, memory and lineage and the model that judged it with its reason,
  written as the administrator's word. A pending row is never handed out.
- **The administrator decides each** on the console's organisation screen with its 플랫폼 전체 node chosen
  (bmo-web's `docs/web.md`, 「조직 기억」), whose server writes the decision under the console's key, or the
  brain's service token where the key is refused; the brain's own screen shows the base read-only (「The screen」). Each is one of three: raised, the candidate moved to
  `active`, a memory of the base from then on; kept in its source, the candidate moved to `invalidated` with the
  reason `kept-in-source`, the source untouched; or dropped, the source moved to `invalidated` in its own brain
  with the reason `dropped` first, then the candidate moved to `invalidated` with the same reason, so it is read
  nowhere. Every move into the base carries the standing `head` (「Org brains」). Nothing is deleted, and each
  decision is a status move the history keeps.
- **The command** is `bmo-brain --config <file> base candidates` (`docs/boundary-api.md`, 「Raising candidates」);
  with `--dry-run` it prints what it would come to and writes nothing.

## Schedules

A memory may hold one `schedule`, the promise it makes: when the brain wakes its agent about it. The memory is
the only source of the promise; a version carries it, and what has run of it is kept apart for the memory's
line of versions: the next turn, the counts, and each telling. A row that is closed or replaced stops ringing,
a `pending` row does not ring, and an org brain takes none.

- **The grammar** is the union of its rules, each one of: moments, a time from now, an interval (from the
  calendar or from when the last was done), an offset from another promise or an anchor, or something
  happening. Days, times of day, exceptions, moves off days off, repeats until done and a condition in words
  narrow or add to them. What can be computed is a rule; a day that cannot be is a date in a list; what no
  signal tells is a condition at an interval, judged by whoever is woken. Every write answers it read back:
  words and the next turns.
- **The clock** sleeps to the earliest turn, at most thirty seconds, and looks again as a memory changes. It
  writes the telling owed and moves the next turn in one transaction. Turns passed while it could not tell
  them are one telling, with how late it is and how many were passed. A telling owed is delivered to the
  receiver's `POST /instructions` until it is taken, at growing intervals up to ten minutes; while it is owed
  nothing more of that promise rings. A promise whose last turn is told and that waits for nothing is moved to
  `done` with the reason `schedule-ended`.
- **Where it wakes** is the schedule's room, or for `private` the private room of `person`, which the receiver
  is asked for; without a person the telling names no room.
- **An order held back** is a `pending` row: it stops ringing, a telling it still owed is dropped, and once approved it
  owes nothing from before. Its schedule is then read from the moment of approval, so a single time that passed
  while it was held never rings. A promise near a `pending` row is `waiting` until that row is approved or closed,
  and is not closed as ended meanwhile.
- **The locks are taken in one order:** a read or write of one brain's schedules takes the brain first, then the
  memory rows, then the schedules. One that spans brains, for an anchor, a signal, a year of holidays or a room's new
  number, takes the brains in the order of their ids. For the first three it lists the promises anew once it holds the
  brains, so one written there meanwhile is reckoned too; one in a brain it does not hold is not. A signal counts as
  heard once the brains are held, so a promise there that was read past its moment while it waited still hears it. A
  ring or a change of a schedule that waited behind a signal counts as made once that signal was heard, and a change
  that waited behind a ring reads no turn again that the ring told, so while a promise's rules and its `shift` stand
  one signal rings it once; a change of the rules may tell of it again, and so may one of `shift`, for an `each` rule
  without a `count`. The list of a brain's schedules and the delivery of a telling take no brain lock. A telling is
  looked at once more right before it is sent, and one no longer owed, its order held back or closed meanwhile, is not
  sent.
- **Signals** are what a unit says happened: an id, an event, its subjects, its moment and the agent that did
  it, never the words said. One is taken once by its id, and kept while a running promise may still read it,
  else seven days. Speech asked of nobody in particular is somebody else's than the agent's own.
- **A signal's turn** rings the rule's `offset` after the signal happened. One told late, its moment already read
  past, rings no sooner than it was told: at once where the offset has passed by then, so a ring that comes in between
  tells of it too. One told on a day of `except`, after another told late took the reading past its turn, waits the
  whole offset from the telling where that falls on a day `except` leaves. A rule with a `count`, and any rule of a
  schedule with `unless`, waits the whole offset from the telling instead, since what comes before a turn decides
  which one is counted or stopped. Its `until` and `by` are measured against the telling; for one held back, and those
  it is waited for beside, once the telling is read past, against the moment it really happened, which no edit moves.
  One of `unless` told late stops no turn.
- **`shift` moves a signal's turn first,** and one told late is held to its soonest moment, the telling or the end of
  its pause, after that. Where the moved turn is over by then, it rings at that moment, or where that is a day off, at
  the same time of the next working day, whichever way `shift` goes; where its offset from the telling rings sooner, it
  rings then. It is held back until then as a pause holds one, unless `except` drops the turn.
- **`except` judges a signal told late by the day it would ring on,** so one whose turn was read past and that is told
  on such a day is dropped where no other of its turns stands. It is judged by the day of its own turn instead where
  that turn was still ahead as it was told, or the ring of another told late took the reading past it. What was read
  last is such a ring, or for an `each` rule without a `count`, one came since the clock's last turn; a turn near
  another promise's late ring counts as one, whatever becomes of that promise once it rang: the row keeps the last
  turn of a rule near another, and whether it stood beside such a ring, and for each such ring the turns the rule gave
  beside it, one counted from the signal's own moment too, with when each rang. It does not count where that promise
  was closed or held back, and brought back, between the late ring it was itself near and its own turn, nor where an
  earlier version wrote the row and that promise was closed, held back or edited since. A turn of `also` or an edit
  may have moved the reading on as well. Once its own turn is over, a signal held back and judged so stays so until it
  rings or is let go of, as where an edit moves its rule's `until` to before it happened, through every other edit,
  skip and pause, whatever day its turn then falls on; before that, an edit whose `except` takes out the day of its
  own turn drops it. One not judged so is judged again as the schedule changes, and a change made on a day of `except`
  may let go of it. So a signal may ring on a day of `except`. Such a turn spends a `count` as any other does, and a
  rule that rings once takes it where it rings sooner than the others, or where none stands.
- **Signals a rule waits for together are judged by the day of the last of their own turns,** whatever day the turn of
  another of them is on, and as one: that turn was still ahead as the last of them was told, or a late ring took the
  reading past it. Once that turn is over, the row keeps with each told late whose day they were judged by, beside its
  own, so an edit of `except` that takes out that day silences none of them. Where that day was one of `except`
  already they are silent; one of them judged by the day of its own turn stays so while it is held back, to ring
  beside another. Under `shift`, a change of the schedule made once the excluded day is over rings them; without
  `shift`, or by a change on that day, they are let go of.
- **The day of its own turn saves no signal whose own turn is on a day of `except`.** It is silent where none of its
  other turns stands. For an `each` rule without a `count`, in a schedule without `unless`, one more turn stands: its
  whole offset after the telling, where another signal told late rang and would have rung between this one's moment
  and its telling had it waited its own whole offset. With turns 26 hours after a signal, Saturdays excluded and a
  clock's turn rung on Wednesday at 19:11, one of Wednesday 15:30 told on Thursday at 11:30 rings on Thursday at
  17:30, and one of Friday 12:30 told on Saturday at 08:30, whose turn is on that Saturday, rings on Sunday at 10:30.
  Without the first the second is silent. With a `count` or an `unless` the first itself waits until Friday at 13:30,
  so the second is told late by then and rings on Sunday at 10:30 as well. A rule that rings once, or waits for
  several signals, has no such turn, nor has a signal told after its rule's `until`. The other's late ring gives none
  either where it was a turn near another promise, or where the other's rule rings once. Under `shift: before` the
  moment the other would have rung at may move to before this one happened, and then there is none.
- **A rule that rings once** rings for one signal: of those told in time the first that happened, or one told late
  whose moved turn comes before that one's; one held back and judged by its own day is taken where the rule rings
  sooner with it. A turn `except` drops is taken only where no other stands. One heard of past the rule's `by` is
  taken only where none was heard of in time for it, or where the turn of those that were does not ring: `except`
  drops it, for a rule that waits for several signals the one they give together, or it went by untold, as in a pause,
  or an edit past that `by` moved it, and the late one is held back. After an edit past that `by`, one held back keeps
  the rule even where `except` drops its turn, and the rule then rings for none heard of later. The deadline rings
  only where, as it rings, one the rule waits for has not been heard of in time, never because the turn of those that
  were does not; once it rang, it is the rule's one turn, and a signal told of afterwards rings nothing. The promise's
  row keeps when each signal told late rang, and the one turn of a rule that rings once, so a promise near it counts
  from the moment it rang; a row that does not say, written by an earlier version, rang no later than it was read.
- **A promise near one told late whose turn `except` drops** counts from the signal's own moment instead, as it does
  where the turn beside the ring is past its rule's `until`. An hour after a promise that rings an hour after a signal,
  Saturdays excluded, a signal of Friday 20:01 told at 23:11 has it ring at 23:11 for 22:01, since 00:11 is on
  Saturday. Where several signals told late rang at once, each gives its own such turn; where the turn beside the ring
  stands, that one rings for them all. The near promise's row keeps the turns given beside each late ring and when each
  rang, through an edit of its rules too, for each whose `near` and zone stay as they are, so no later edit rings one
  again. An edit of the other promise's rules makes that one tell of its signals anew, yet a turn counted from a
  signal's own moment that was still to come rings at its time, as long as a rule of the other still gives that moment.
  One moved by hand rings once, at the moment it was moved to, though another turn rings, a pause ends, `except` is
  lifted, either promise's rules are edited or the signal is let go of before then, unless `except` comes to take out
  the day it was moved from or its own `near` changes; one moved again after it rang rings again then. Where one is
  skipped by hand, or passes in a pause or under `unless`, and `except` is lifted after, the turn counted from the ring
  rings. The promise stays silent where the turn counted from the signal is dropped too, is outside its rule's `start`
  and `until`, or was read past already. So it may beside a second late ring: with one of Friday 20:15 told at 22:30 it
  rings at 23:30, and one of 19:50 told at 23:40, whose turn counted so is at 21:50, does not ring it. A turn an
  earlier version left silent so rings once when the promise is next read, while that signal is kept and its turn is
  still ahead of the last one read.
- **A `count`** takes turns in the order they count from. The promise's row keeps which rang, and those have spent it
  wherever they stand among the turns, a deadline too, so a signal told of afterwards does not ring past it. A turn
  `except` drops, or one read past unrung, takes a place too, save where a deadline that rang has it, so the rule may
  ring fewer times than its `count`, and a signal held back whose turn counts after those places may not ring. A rule
  near another promise gives a place to each ring of that one, in the order they rang, though `except` drops the turn
  beside it; all the turns beside one late ring share its place, and turns of one moment share one. A turn counted from
  a signal's own moment rings where turns beside fewer rings than the `count` have rung, though the places are taken.
  Beside a ring of the other that was itself counted so, no place is taken, so in a chain of three the last may ring
  more often than its `count`. Once a pause of that other promise is lifted, its turns from before the pause may no
  longer show, and the places they took are then forgotten, so a rule near that promise may ring more often than its
  `count`. A row an earlier version wrote does not say which rang, and one whose signals were let go of after their
  seven days says it no more. Then only the number of tellings is known: as many of the turns that are over have spent
  it, none that `except` drops and none still to come. A promise near the rule does not ring for one of those that the
  `count` had left out, as long as the signals whose turns rang are still kept; once they are let go of, it may. There
  the rule may ring more often than its `count`, since one telling may have told of several signals, a signal let go of
  is no turn any more, and neither is a deadline once a signal in time for it is told of.
- **A signal told in time is owed no turn that was read past,** as where `shift: before`, an `offset` before the
  signal or a telling still owed leaves it behind the ring of another told late, or where an edit made while a telling
  is owed passes over the turns due behind it. One told after such a ring, of a moment from before it, is itself told
  late, so `except` may drop the turn it then has. A promise near one with `unless` reads its turns anew from its own
  last reading, so there a signal of `unless` may pass over another turn than it did for the promise itself.
- **A pause with an end** rings no turn that falls in it, save that of a signal told late, in the pause or before it
  was set. That one rings once as the pause ends, or after it where its offset or `shift` puts its turn past the end,
  and those that meet at the end are one telling; a pause lifted early rings it at once, or at its own turn where that
  is later, and a longer one at its new end. A signal told late is held back, for each rule by itself, from its
  telling until its turn has rung, so a pause set in between finds it. One told in time is not: a pause passes over a
  turn of its that falls in it. One of several a rule waits for before the last has come, and one told after a rule
  that rings once let its turn go by, are held back by a pause or a day off alone. A change of the clock's turn at the
  same moment leaves it ringing. The promise's row keeps the signal's id with its rule's place, and those by the day
  of whose own turn, now over, `except` judges it, until its turn has rung or was passed over, through every edit,
  version, merge and undoing of a merge, and the signal is kept as long. An edit hands it to the same rule wherever
  that now stands, and where that is gone to the rules that are new. Rules written anew count its offset from when
  they were written. A `pending` or closed row lets go of it, and a brain file carries none. A signal told late in a
  pause without an end rings after the resume only where its offset ends after it; one held back already as that pause
  was set rings all the same.
- **Anchors** are times a unit keeps in the brain under its own name, such as an event it moves; a promise
  near one follows it.
- **Public holidays** are computed for the countries the brain knows, and a year tabled by a caller stands in
  place of what is computed. A country neither knows is refused at the write; an unconfirmed year is said in
  the telling.

## What the brain acts on by itself

- **Its clock,** every minute: it prunes its event window, the recall times older than `recall_times_days` and
  the signals nothing reads, brings every brain it holds up to the database, deletes the noted changes none of
  them can still need, and wakes its embedder, which another process's write does not reach. The promises that
  fall due are told on a clock of their own (「Schedules」).
- **One unit is called:** the receiver, to wake an agent for a promise and to ask a person's private room. The
  models its configuration names are asked over the gateway, to embed, to rerank, to read an answered ask's
  rows (「Recall」) and, in a tending a caller asked for, to tie, merge and check (「Tending」); what it holds is
  written by its callers and by that tending. Two of its commands reach out besides, each an act of its
  deployment or its administrator rather than of the service: the chain declaration (「The layers a reading
  takes」) and the candidates of the base (「Raising a memory to the base」).

A promise is the brain's. Running a command that checks something, and watching it, are not: a wait is a tool
run outside the brain, which holds what it waits for itself.

## What the brain holds besides brains

Its event window, the changes noted for the brains it holds, the times of its recalls, and what a promise reads
that belongs to no one brain: the signals other units told it, the anchors they keep, and the tabled public
holidays. Every member a caller reads or writes besides stands inside a brain: an episode is an `episode` row; a
reference piece is a memory of a reference type in a layer; a room's rule is a `rule` memory; a reminder is a
memory with a schedule; a session's loaded documents and its handoff note are the agency's session records. No
row is held under a caller's opaque scope: a brain's count of its searches and the misses it keeps (「What the
brain counts」) are its own, let go with it, as are the times of its recalls.

## The schema

- **The schema starts at the 1.0.0 baseline,** one migration that makes every table, index and sequence the
  store holds and the event floor's one row. Every later change to the schema is a migration after it, run
  by the service as it starts.
- **A memory's labels are the caller's, and the store holds no closing mark among them.** A row's close is its
  status, `validTo`, `supersededAt` and reason. The migration after the baseline removes, once, the labels rows
  imported from an earlier memory store carried for their close, `done_text`, `down_reason` and `down_at`, from
  every row of every brain, closed rows included, and changes nothing else; no caller writes or reads them.
- **An install from before 1.0.0 is taken as it stands.** A database whose record of migrations names every
  migration of the last release before 1.0.0, and nothing else, already holds the baseline's schema: the
  service rewrites that record to name the baseline alone, in one transaction, and touches no table and no
  row. A database whose record names only part of them is refused at start, with the version it stopped
  at; it is brought to the last release before 1.0.0 by that release first.
- **A version from before the held back orders does not start on a database they ran on,** since the record
  names migrations it does not hold, theirs and that of the signals a pause holds back. Going back takes four
  steps in order: stop the service, back the database up, run `docs/held-back-orders-undo.sql`, start the
  earlier version. The SQL closes every order still held back as `invalidated` with its reason kept, drops who
  held an order back, every verdict on a pair of orders and the signals a pause holds back, and takes both
  migrations out of the record; the later version runs them anew when it starts. The version just before reads
  brain files of shape 1 to 9 and not shape 10, so the brain is exported again from it. The schedules and their
  tables are an earlier migration's, and stay but for that one column.
- **The records' rows are never deleted alone.** The earlier version then starts, but does not read who held an
  order back, so a caller with the service token can approve one, and the later version fails to start, since
  the columns and the table it adds stand already. The same SQL mends such a database; an order approved
  meanwhile stays approved.

## The screen

The brain's console bundle is the screen where a person sees a brain's long-term memory and sets an agent's
right. The agent never uses it: the agent reads and writes through the brain's tools, and the screen shows
what came of that. What a person changes there takes the shape a tool's change takes, a new version or a
status move, and nothing is deleted. The screen is built from `client/` as a browser module on bmo-ui's
console bundle contract and served by the brain itself (`docs/boundary-api.md`, 「The console bundle」).

- **Four languages.** The screen's words come in English, Korean, Japanese and Simplified Chinese (`en`, `ko`,
  `ja` and `zh-CN`), one pack each under `client/i18n/locales`, every pack holding the same keys with the same
  placeholders; the bundle answers all four and the screen speaks the console's own locale.
- **Who opens it.** An administrator, and no member. The brain does not know who sits at the screen: the
  console relays it under its own key, or its own token where the key is refused, with the reader's role, and the screen shows every brain the brain
  keeps. A write from the screen carries the screen's own `actorName`.
- **An org brain is read here and written on the organisation screen.** Every brain of kind `org`, the base
  among them, is chosen as any brain is and shown read-only: its memories, layers, subjects, versions and figures
  read as an agent brain's do, and nothing on the screen writes into it. The create button stands disabled, its
  tooltip saying why, so there is no teaching and no layer added; the row view holds no editing, no moves, no
  confirmation and no restoration; the index changes no layer's or subject's description and carries no layer,
  and no piece is dropped on a layer; the layer view's pieces are neither carried nor moved up and down. One
  muted line under the heading of every view says that an org brain is read here and written on the console's
  organisation screen, 조직 → 조직 기억 in the Korean pack (bmo-web's `docs/web.md`, 「조직 기억」), whose server
  writes it under the console's key, or the brain's service token where the key is refused, with the writer's
  standing. The rule is the screen's: the routes
  answer an org brain's writes as 「Org brains」 states. An agent's brain is written here as stated below.
- **One title bar, holding only the name.** The screen's route asks for the console's one title bar (bmo-ui's
  `docs/console-bundles.md`, 「The title bar」). Under a console that offers it, the screen draws no bar of its
  own; standing alone, it draws its own bar with the screen's name. Either way nothing but the name and its mark
  stands in the bar: the screen's action on the screen as a whole, the reading language's toggle, stands at the
  right end of the toolbar directly under it, as bmo-ui's group of small icon buttons that folds into one menu
  where the toolbar has not the room for it, and the create button stands after it. The screen is opened from no
  other screen, so it has no way back.
- **One create button.** The screen creates from bmo-ui's one create button (`docs/components.md`, 「Creating」, in
  bmo-ui), named for what the screen makes, a memory or a layer, and its press opens a menu of the two: teaching
  and adding a layer. On a wide screen it is the grey icon in a cell of its own at the toolbar's right end, its
  key `n` named in its tooltip; on a phone it floats at the bottom right, and every scrolling view and the memory
  open keep the layer's create room at their scrolling end, so their last line stands clear of it. It stands
  disabled while no brain is chosen, and while an org brain is, its tooltip then saying where an org brain is
  written. Nothing else on the screen creates: no button in the index or the toolbar of the screen's own.
- **One brain at a time.** The toolbar's first control, on a phone the index's, chooses the brain among those
  `GET /brains` answers, each by its name, so an unlisted one is not among them. The screen shows a brain's own rows, so no list ever mixes two brains.
- **Three panes.** The index on the left, the view in the middle and the memory open on the right. The right
  pane stands only while a memory is open; with none open the view takes its room. On a phone the view is the
  body, the index rises from the bottom edge and a memory stands over the view.
- **The memories stand as the console's shared table where their pane holds it** (bmo-ui's `DataTable`, the
  record browser's close grid): its column names held overhead while the rows scroll, a row pressed to open its
  memory, and every column's width moved by dragging the edge of its name. Its text column takes the room left,
  never less than 8rem; every other column — the type, the layer, the status, the importance and the start of
  validity — keeps one narrow width of its own down the whole table, a value too long for it cut with its whole
  value in the cut line's tooltip; no name ever stands over another. The table fills the view and scrolls its
  own rows; under a subject's sheet it takes its own height and the view scrolls both. Where the pane is
  narrower than 588 pixels, as it is beside an open memory, the rows stand stacked as on a phone, with no names
  over them.
- **The memories are read fifty at a time, the next fifty as the list's end comes into view** (bmo-ui's
  `NextPageFoot`, its `docs/design.md`, 「Lists」): placeholder rows stand at the end while a page is on its way,
  a page that fails leaves the memories already read and stands its reason with a retry in its place, and
  nothing stands under the last memory. Nothing is pressed to read more.
- **One toolbar** under the title bar carries the brain, the view, the words and one button opening the other
  filters (the status, the type, the order, the key and the label), with the screen's actions and its create
  button at its end,
  and nothing else is a toolbar: a view's own controls stand at the end of the view's heading, and every
  filter standing apart from its default shows there as a chip. So the row is narrow enough for its end to stand
  in sight under a console's sidebar. Where the toolbar has less room than a bar needs to stand its actions,
  measured on the toolbar itself rather than the window, the words join the other filters and the actions fold
  into one menu; on a phone the brain is chosen at the head of the index's drawer as well, so the row fits
  the phone's width. Every control in the toolbar is the
  library's small size, a button at its own size with its hover on its own shape, never a cell stretched to the
  toolbar's height, and the same holds for the buttons of the view's heading and of the row view's heading.
  Every select carries a visible label naming what it chooses (the brain, the view, the status, the type, the
  order), and its value reads as words a person understands, with its count: the live memories, a status,
  every type but episodes, a type by its name. On a phone the view is chosen by a labelled select rather than a
  row of marks. Every select on the screen, the toolbar's and the filters' as well as a memory's layer and a
  teaching's layer and judgements, is bmo-ui's one value select (its `docs/components.md`, 「Choosing a
  value」): a list of more than seven choices opens with a search field and one of seven or fewer without, by
  the layer's rule and never the screen's.
- **The index** stands on the left in three tabs, 레이어, 대상 and 유형 in the Korean pack, each with one line under
  the tab head saying what it lists and that choosing one narrows the view. The layers, in position order,
  each with its description and its count of live memories, the unfiled last; the subjects, grouped by type,
  each called by its newest active `name` memory or else by its type and key; the types in use, the reserved
  ones first, each with its count of live memories. Each list is read a page of fifty at a time, the next
  page as the index's end comes into view (bmo-ui's `NextPageFoot`, its `docs/design.md`, 「Lists」):
  placeholder rows stand while a page is on its way, a page that fails leaves the rows already read and
  stands its reason with a retry in their place, and nothing stands under the last row. The search box above
  the lists narrows each at the brain by the words, a page at a time. The counts beside the rows are read for
  the groups on screen alone, a layer's or a subject's by its id, and the unfiled's on its own. A chosen row
  stands highlighted and is scrolled into sight, the tab holding it is the one open, and choosing it again
  clears it; a choice standing past the pages read is read by its id, so its name stands and its row is
  brought into sight. A layer is carried by the pointer, a drag handle at its left, to another place among
  the layers, a line marking where it will land, while every layer is read and no words narrow the list; a
  piece of the layer view dropped on another layer, or on the unfiled, the row under it highlighted, moves
  there as a new version after its last piece, a persona piece asked first; dropped on its own layer, it
  writes nothing. While a piece stands over the index, the layer view shows no line of its own.
- **Every choice narrows the view, or says why it cannot.** A layer, a subject or a type chosen in the index,
  and every toolbar filter, narrows whatever the view shows: the memories, the layer's items, the memories
  around the map's centre, the bubbles. Where a view cannot honour a choice (the version timeline shows one
  lineage, so it honours none; the layer view and the map keep their own order), that choice is disabled there,
  in the index and among the filters alike, with one line saying why, and it is never silently ignored. The view
  scrolls back to its start whenever the choice changes.
- **The heading** stands at the top of the middle pane and names exactly what is shown: the brain, the view,
  each choice standing (the layer, the subject, the type, the status, the words, the key, the label), each
  removable on its own, and the count of what the view holds under them. One press beside them clears every
  choice. The view's own controls stand at its end: the layer view's switch between its items and the prompt
  source and its export, the bubble chart's grouping and its table.
- **The memories** stand in the middle as a table on a wide screen and a list on a phone, narrowed by the
  filters, which are the memory list's query as it stands: status (live, that is `active` and `pending`, by
  default, or any one status, or all), type (every type but `episode` by default), layer, subject, key, label
  and words, each status and type with its count. They are ordered newest first by `validFrom`, or by
  importance or use; a layer's memories by their position. The filters, the view and the memory open stand
  in the address, so an address handed on opens the same row. The screen's lists are a person's view of the
  brain, not the agent's reading, so they record no use (「Use」).
- **Promises.** A memory that carries a `schedule` shows it on its row: read back in the screen's language
  where the packs cover every part of it and in the brain's English sentence otherwise, its next turns, what
  was told, and skipping, moving, pausing, resuming, editing and removing it. An edit is saved only after the
  brain has read the draft back (`POST /schedule-previews`); the common shapes are fields and the rest JSON.
  The memory list shows when each rings next.
- **Names in the reader's language.** A type, a subject's type and a status are shown by their names in the
  language pack, a type the pack does not name by its own word; no code, enum word or JSON stands in the
  screen. The search takes the shown name as well as the brain's word: the screen sends the names its pack
  gives the types with the words typed, and the brain matches a type by the name given for it, so a reader
  finds a reserved type by the name the screen shows and the match is marked on that name. The brain stores
  none of the names; the caller's words stand in the query alone.
- **The row view** stands on the right, or over the list on a phone, under a heading naming the memory (its
  type's name and its number) with a close control at its start and its own actions, editing and its version
  timeline, as labelled icon buttons at its end. It has no tabs: its sections stand one under another, the
  text, the moves, then the fields: the type, the key, the layer and position, the subjects as chips, the
  grounds (the `episode` subjects and a learning's source), the status with its span, the version history
  (which version it is, the versions before and after it, the row that superseded it), the use (how often, when
  last, the importance), the moment of its consolidation, its writer and its labels. A superseded
  version opens under a band leading to the live one.
- **A fixed row** (「Versions」) carries its mark in the list, the layer view and the row view, and offers no
  edit, no move down and no carry: a pending one is still approved, and any is still confirmed. The row view fixes
  a live row no holder left and lifts its fix. A layer's move that would have to write a fixed or a held row
  writes nothing and says why, and teaching offers no strengthening or contradiction of a fixed memory.
- **Moves.** Only the moves the status table allows stand as buttons: an `active` row is done or
  invalidated, a `pending` row is approved to `active`, done or invalidated, a `done` or `invalidated`
  lineage is restored, a superseded row has none. A move down asks for its reason; a move to `done` may take
  the words it ended on, written as a version and moved in one call. Confirming a row records a
  confirmation.
- **Editing in place.** An edit of a live row's text, type, layer, position, subjects, importance or labels
  is saved as a new version. An edit is made over the version read: where another writer wrote a version in
  between, the brain refuses it with a conflict, and the screen shows the new version and keeps the words
  being written. Every write the row view makes meets a refusal the same way: it reads the row again and says
  in the reader's own language what the row now stands for, that a service of the deployment left it and keeps
  it from here where a holder's key stands on it, and that another writer moved it first where none does; a
  refusal of any other kind is told as a failure to save. A closed version, an episode's text, the fields the
  brain sets (ids, lineage, `validTo`, the use, the moments) and a subject's type and key and a layer's name
  are not editable. A layer is added from the create button, by its name and description; its description and
  position, and a subject's description, are changed in place in the index.
- **Teaching.** A person teaches through the write judgement: the screen shows the live memories most like
  the words to teach, at most ten, the person judges them as a duplicate, a strengthening, a contradiction or
  new, and one learning with the source `owner` applies it. A piece placed at a position in a layer, a
  persona's, a lore's or a knowledge piece, is written as a memory into that layer.
- **The reading language.** The brain's memories and its persona are English, and the person at the screen may
  read another language. A toggle among the screen's actions chooses the reading language: the console's own
  locale by default, or English. In a language other than English, a memory's text wherever it stands (the list,
  the row view, the timeline, the layer view and the memories offered while teaching), a subject's summary and a
  persona layer's prompt source are shown translated through the translator the console names, page by page as
  they are shown; each translated text in the row view, the timeline, the summary and the prompt source says so on
  a line above it, where one tap puts its English original in its place, and the toggle turns every text back to
  English at once. The English stands while a translation is on its way, so a translation never holds the English
  view back, and where one fails, or the translator stays too busy to read a text and answers it untranslated, the
  English stays, without the translated label or the link to an original, with one sentence saying so. Where the
  console names no translator, the toggle does not stand and the screen reads English.
- **The last night's sleep** (지난밤 수면 in the Korean pack) stands as a card at the head of the memories, folded,
  for the brain chosen: the newest live `reflection` labelled `sleep` (「Sleep」), headed by the date it slept for and
  how long ago it was written, its words in the reading language as every memory's text is, and a press that opens
  the row. A brain that has never slept shows no card, and the card stands whatever the filters.
- **A subject's summary** (인물 요약 in the Korean pack) stands folded over the memories narrowed to that
  subject, headed by the subject's name, as the brain renders it from the facts about it (「A person is a
  subject」), and not at all where the subject has no fact.
- **Writing in another language.** The brain's rows stay English: no word of another script reaches a row. Words
  typed in the console's own language to teach, to edit a text, or as a move's reason or the words a row ended on,
  read as such by holding Hangul, kana or Han, are translated into English through the same translator before they
  are saved, and the screen shows the English to confirm, with a label saying it was translated; the English,
  which the person may still change, is what is saved. Where the translation fails, the words come back
  untranslated, or no translator is named, the screen says so in one sentence and saves nothing until the words
  are English.
- **The layer view** (레이어 in the Korean pack) reads the persona and the lore like a book: the layer chosen in
  the index, the first where none is, its items in position order, each with a drag handle at its left,
  carried by the pointer to another place, a line marking where one will land, or moved up and down by their
  buttons, each move written as new versions of as few items as the order allows, narrowed by the type, the
  subject, the status and the words. A persona layer shows its prompt source, the very bytes the brain hands a
  system prompt, placeholders left as they stand; the prompt source is the whole layer's and no filter narrows
  it. A change to a persona item is asked first in bmo-ui's question dialog, which says that the prompts built
  on it start their cache afresh once. A layer is exported as a brain file from here.
- **A version timeline:** one lineage on a time axis, each version a point at its `validFrom` and a bar for
  the span it held, the point's colour its status and its mark its writer; the rows a merge folded into it
  reach it as lines, and the episodes a conclusion rests on stand under the axis at their moments. A point
  opens the version with the words it changed from the one before.
- **A bubble chart:** one bubble per type or per layer, its horizontal place the group's mean importance,
  its vertical place the mean use and its size its count of memories under the filters, so the important
  memories that are seldom used stand at the lower right. A bubble narrows the list to its group, and a table
  shows the same figures.
- **A mind map:** one subject at the centre, its memories under the filters around it coloured by layer, the most
  used first and the rest folded into one count, and the other subjects those memories reach outside them. A
  memory opens its row; an outer subject comes to the centre.
- **The node view** lists the brain's nodes, narrowed by the words. A node opened shows the ways it is said and
  the memories tied to it; its words are changed as a new version, a phrasing is added or removed, and it is
  merged with another node of its type. A memory's row view lists its nodes by relation and ties or unties them,
  and teaching offers the nodes near the words before a new one is named. The node of every turn and an org
  brain's nodes are read alone.
- **Live.** The screen reads the brain's event stream narrowed to the brain it shows, and reads again the
  rows and counts an event touches.

A repository's documents, the rulebooks, the docs and the agents' instructions, are not here: a checkout is
read in the review screen, and the composed system prompt is the agency's to show.
