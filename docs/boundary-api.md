# The brain's boundary

This document states every route the brain service serves, the events it publishes, its harness plugin and
every code it answers with. The OpenAPI document generated from the service's own types,
`docs/openapi.json`, is the same contract in machine form, and a test fails where the committed document
differs from what the code generates. The wire format and the API design rules are the common ones of
bmo-chat's `docs/conventions.md`; this document takes them from there and states only what is the brain's.

## What the brain is

An agent's long-term memory as a service (`docs/design.md`). The service keeps many brains, each an
account's and one agent's: its subjects, its layers and its memories, one row a version. A turn asks a
brain's recall for a block under a token budget; a persona is rendered as the same bytes until a piece
changes; a brain moves in and out as a brain file. A memory may hold a schedule, for which the brain wakes its
agent (`docs/design.md`, 「Schedules」). The brain never executes, and calls one unit, the receiver.

- **A brain is keyed by `accountKey` and `agentKey`,** strings the caller gives and the brain never reads,
  and is of the kind `agent` or `org` (`docs/design.md`, 「Org brains」). Every subject, layer and memory
  belongs to one brain and is reached under its id.
- **What a caller keeps stands inside a brain,** but the signals, anchors and tabled holidays a promise reads
  (`docs/design.md`, 「What the brain holds besides brains」). A memory's `key` and `labels` and a subject's `type` and `key` are the caller's; the brain gives none of them
  a meaning, but that a room's move renames the room where they name it (「Moving a room」).
- **The brain acts by itself on its clocks alone:** every minute it prunes the event window, the recall times and
  the signals nothing reads, brings the brains it holds up to the database and wakes its embedder; and it tells
  the receiver of each promise that falls due (「Schedules」).

## Configuration

The binary, `bmo-brain`, reads the TOML file `--config` names at start and holds it for its life. `bmo-brain
--config <file> serve` runs the migrations and answers on the listen address; `bmo-brain --config <file> health`
asks the service the file names whether it is ready and ends; `bmo-brain --config <file> console-reach`
prints, as one JSON object for the testbed's console probe, the service's `address`, the `consoleToken` and the
service's `token`, both credentials, and fails where the file names no `[console]`; `bmo-brain --config <file>
embed` embeds every live row lacking a vector of the configuration's model, deletes the other models' vectors once
none lacks one, prints how many it embedded, and ends (`docs/design.md`, 「Vectors」); `bmo-brain --config <file>
chain declare` declares the brain's kinds on the delegation chain (「Declaring the chain's kinds」); `bmo-brain
--config <file> base candidates` raises the candidates of the base from a source brain (「Raising candidates」). The
MCP server, `bmo-brain mcp`, takes no configuration file (「The harness plugin」). The binary declares no noun, so
the platform's `bmo` hands it no command.

| Setting | Key | What it is |
|---|---|---|
| listen address | `listen` | where the service answers |
| token | `token` | the service's bearer token, which reaches every route but the console bundle's (「The console bundle」) |
| console | `[console]` | the console bundle (「The console bundle」), where the brain serves one: `token`, the console's bearer token, which reaches what the screen uses; `bundle`, the folder the build of `client/` wrote the module, its stylesheet and its words into, the release's `console` where none is given; `calls`, the other services the screen calls through the console, each by the service name its own manifest gives it, which the manifest names under `calls`, none where none is given |
| database | `database` | the address of the brain's own PostgreSQL database, which holds its tables and nothing else |
| embedding | `[embedding]` | the embedding model the brain searches by meaning with (`docs/design.md`, 「Vectors」), none where it is not named: `address`, the LLM gateway's base address, whose `/v1/embeddings` it asks; `key_file`, the file holding the gateway's bearer key, read at each ask; `keyed`, whether the gateway takes the brain's key, asked first, and where unsaid whether `key_file` is `env/llm-gateway.key` under the data root, the platform gateway's own; `model`, the model name, `embedding` where none is given; `dims`, the vectors' length, 1024; `batch`, the most texts one ask carries, 32; `max_tokens`, where a text is cut by a conservative count (a CJK or Hangul character one token, any other three characters one), 480; `query_timeout_ms`, how long an ask waits for its query's vector before it goes by words alone, 500; `query_instruction`, the instruction a search's query is embedded after, `Given a question, retrieve memories that answer it`, none where it is empty; `recall_instruction`, the one a recall's words are embedded after, `Given what an assistant is asked or about to do, retrieve the rules, lessons, facts and current state it needs to do it right`, none where it is empty; `retry_pause_ms`, how long the embedder waits before it asks the gateway again after an answer that gave no vectors, 30000; `unknown_model_pause_ms`, how long it waits before looking again after the first answer that it does not know the model, 60000, doubled for each such answer up to `unknown_model_pause_most_ms`, 3600000, and while that state stands a search asks the gateway nothing at all |
| schedule defaults | `[schedule]` | what a memory's schedule takes where it names none: `zone`, an IANA time zone, the machine's where none is given; `country`, the two-letter code of the public holidays that count, none where none is given |
| reranker | `[reranker]` | the model recall's searched part is ranked again by (`docs/design.md`, 「Recall」), none where it is not named: `address`, the LLM gateway's base address, whose `/v1/rerank` it asks with `model`, `query` and `documents` and which answers `results`, each `index` and `relevance_score`; `key_file` and `keyed`, as for `[embedding]`; `model`, the model name, `reranker` where none is given; `max_tokens`, where the words and each row's text are cut, by the same conservative count, 480; `timeout_ms`, the most one ask waits for the answer, 500, less for a recall where the rules' `recall_ms` less `answer_reserve_ms` leaves less (`docs/design.md`, 「Recall」) |
| classifier | `[classifier]` | the chat model the candidates of the base are judged by (`docs/design.md`, 「Raising a memory to the base」) and each answered ask's best rows are read by (「Recall」), none where it is not named: `address`, the LLM gateway's base address, whose `/v1/chat/completions` it asks; `key_file`, the file holding the gateway's bearer key, read at each ask; `keyed`, as for `[embedding]`; `model`, the registration's name; `max_tokens`, the answer's ceiling, 400; `concurrency`, how many asks stand at once, 4 |
| data root | `data_root` | the data root whose `env/brain.env` the brain's tool reads the service's address and token from; the `tool-env` verb writes it. The service reads `env/receiver.env` under it at each telling: `RECEIVER_ADDRESS`, and `RECEIVER_TOKEN` for a brain with no key of its own |
| rules | `[rules]` | the numbers the brain reads by (`docs/design.md`), each with a default: `budget_tokens`, `searched_share` (the share of the budget the searched part may take whatever the core and the owed rows spent, from 0 to 1, a third), `recall_ms` (the time a recall keeps to, within what is left of which the reranker is waited for, 1000), `answer_reserve_ms` (how long before it the waits for the words' vector and the reranker end, 300), `short_before_ms` (how long before it a recall with no answer yet begins a short one, at least `answer_before_ms`, 150), `answer_before_ms` (how long before it what a recall has is sent, 50), `vector_candidates` (how many rows nearest in meaning join a search's candidates, 40), `recall_nearest` (the same for a recall, and as many nearest its last pieces, 100), `score_candidates` (the most rows of a recall with a vector that are scored, 100), `read_rows_quiet` (the most rows, first by score, the reading after an answer judges where no other ask waits in line, 50), `read_rows_busy` (the same where another waits, 40), `read_batch` (the most rows of one of its questions, at least 1, 5), `read_chars` (the characters of a row a question carries, 320), `read_ms` (the most an explained ask's reading is waited for, 20000), `reads_at_once` (the most asks read at once, at least 1, 8), `reads_waiting` (the most asks in line past those, the oldest past it given up, 3000), `read_keep_ms` (how long an ask may wait in line and still be read, twelve hours), `read_wait_ms` (the most one question of a reading from the line is waited for, 900000), `read_retry_ms` (how long after a question failed it is asked again, 2000), `read_reuse_ms` (how long an ask of the same words takes a whole reading's result, a day), `asks_kept` (the newest asks read, of each brain, whose vectors are held for the asks like them, 5000), `past_floor` (the cosine with a past ask from which what it needed and had no need of counts, 0.45), `past_scale` (what a likeness past it is multiplied by, 5), `past_close` (the cosine with a past ask from which a row it needed is brought to be scored with the rows near the words, 0.75), `recall_floor` (the score such a row of the searched part has at least, -2), `recall_rows` (the most such rows, 10), `score_reranked` and `score_unranked` (the score's weights where the reranker answered and where it did not, each a table of `constant`, `cosine`, `rerank`, `speaker`, `other_room`, `repository`, `other_repository`, `importance`, `age`, `needed`, `passed`; a table that is written names all of them), `rrf_k` (the rank offset of Reciprocal Rank Fusion, 60), `ppr_restart` (the share of recall's walk that restarts at the turn's seeds at each step, above 0 and at most 1, 0.5), `ppr_epsilon` (the residual per link below which the walk leaves a node unexpanded, above 0, 0.0001), `actr_decay` (how fast a use's part in a row's activation falls with its age in days, 0.5), `actr_threshold` (the activation a row of recall's searched part has at least, 0), `rerank_candidates` (the most rows of a recall with no vector the reranker is given, at least 1, 40), `rank_rows` (the most rows of a recall with a vector, first by score, the reranker is asked about within the recall, 48), `rank_turn` (the most rows of one ask of it, the asks made one after another, at least 1, 8), `rerank_cliff` (the least drop between two neighbouring reranker scores at which the searched part is cut, above 0, 0.3), `bm25_k1` (how far a matched stem's weight saturates with a row's length, 1.2), `bm25_b` (how much a row's length relative to the brain's mean weighs on a matched stem, 0.75), `mmr_lambda` (the weight recall's selection gives relevance against overlap with the rows already in, 0.7), `core_fact_cap` (the most facts of one speaker's sheet the core of a recall carries, 8), `hit_times_kept` (the most use moments a memory keeps, 64), `same_session_ms` (the span of one session, an hour: the window around a tag in the consolidation order), `tag_importance` (the importance at which an unconsolidated episode tags its room's episodes around it, 8), `misses_kept` (the most misses of its searches by words a brain keeps, the newest, 5000), `recall_times_days` (how many days the times of a recall are kept, 30), `previous_value_days`, `condition_share` (the share of a condition's words a turn holds before it matches, 0.5), `node_match` (the cosine at which a turn matches a node, 0.66), `node_instruction` (the lower one at which an instruction attaches, 0.52), `node_hops` (the steps crossed from a matched row by shared matters, 2), `common_stem_share` (0.05), `node_similarity` (the cosine at which a node a learning would make is near one that stands, 0.8), `consolidation_threshold`, `rumor_fade_days` (how long a live rumor stands neither used nor written before its rank fades, 30), `rumor_fade_weight` (the weight whose natural log a faded rumor's activation takes, 0.5), `duplicate_similarity` (the cosine at which two rows about one subject are a duplicate candidate, 0.88), `duplicate_word_share` (the stems' overlap at which they are, 0.6), `duplicate_rows_per_subject` (the newest rows of one subject compared, 400), `conflict_similarity` (the cosine at which two of the owner's orders about one person or room are an order conflict candidate, 0.55), `conflict_word_share` (the stems' overlap at which they are, 0.2), `node_merge_similarity` (the cosine at which a tending compares two nodes of a kind, 0.85), `check_asks` (the newest different asks a tending checks, 150), `check_nearest` (the rows nearest under each embedding it gathers for one, 110) |

Deployed, the file stands under the data root as `env/brain.toml`, and each release links to it as `brain.toml`.
The service runs as the user unit `deploy/bmo-brain.service`, the repository's one service: a deployment restarts
it, waits on its health command, `bmo-brain --config <deploy tree>/brain.toml health`, and rolls back where it
does not come up ready. Before its flip it waits for quiet (`testbed.toml`, `quiet`): the receiver's `quiet`
command, run by its deployed path, says whether a chat turn or a research run stands under way that the restart
would cut (the receiver's `docs/boundary-api.md`, 「The service and its commands」). The health command asks the
listen address (an unspecified host asked at the loopback one) with the token, waits for the answer however long
it takes, and ends 0 where the service answers ready and 1 where it answers otherwise or its connection is refused
or breaks, saying why on its error stream. A stop (SIGTERM or an interrupt) ends every open event stream and lets
the calls under way finish, and the service then ends; the unit waits for that and never escalates the stop to a
kill.

## Common rules

- **Auth.** Every route, `GET /health` among them, needs `Authorization: Bearer <token>`, the service's
  token or the console's; a missing or wrong token is answered 401 `unauthorized`. The service's token
  reaches every route but the console bundle's, where it is answered 401 `unauthorized`; the console's reaches
  only the console bundle and what the screen uses (「The console bundle」), and any other route is answered
  403 `forbidden` to it. A unit may present its key instead (「Who may call」).
- **Pages.** A list answers `{"items": [...], "more": boolean}`, oldest first by the member's `id` where its
  route names no other order, and is paged by `after` and `limit` (50 where none is given, at most 500).
  `after` names the member the page read last ended on, and the next page begins past that member in the order
  the list stands in: the member's `id` where the list stands by `id`, or the word the list stands in order of
  where it has no `id` (`GET /types` pages by type name).
- **Times** are epoch milliseconds. **Ids** are signed 64-bit integers the brain assigns.
- **Strings.** `text` of a memory is not blank and at most 64000 characters, and a `recallCondition` or
  `releaseCondition` not blank and at most 1000. Anything outside is answered 400 `bad-request`.

## Health

`GET /recall-times?since&until` (milliseconds; the day up to now where unsaid) answers what the turns', steps'
and shared recalls kept in that span came to: `since`, `until`, `recalls`, `over` (past `recall_ms`), `short`,
`cut` (left by their caller), `medianMs`, `p95Ms`, `maxMs`, `readingMedianMs`, `embeddingMedianMs`,
`rankingMedianMs`, `choosingMedianMs` (each null where none was kept), of those with rows to rerank `rankedAll`,
`rankedSome` and `rankedNone`, `readsWaiting` (the asks in line to be read now) and `slowest`, ten at most, each
`brainId`, `at`, `purpose`, `totalMs`, the four stage times, `toRank`, `ranked`, `byMeaning` and `outcome`
(`whole`, `short`, `cut` or `failed`). No words of an ask are kept, and the console's token does not reach it.

`GET /health` answers `ready`, `reason` (null when ready), `version`, `rules`, the numbers the brain reads by less
`conflict_similarity` and `conflict_word_share`, which a client older than them would refuse, and
`searches`, each brain's count of its asks by words: `brainId`, `asks` and `misses` (`docs/design.md`, 「What the
brain counts」), for every brain that has been asked; and `embedding`, null where the configuration names none,
else its `address`, `keyFile`, `model`, `dims` and `batch`, `vectorised` (the live rows holding a vector of the
model), `lacking` (the live rows holding none), `vectorAsks`, `wordAsks` and `vectorSkipped` (the asks since the
service started that searched with vectors, by words alone, and by words alone because the gateway gave no
vectors), `rejected` (the live rows the model refused even cut to 64 tokens, passed over until the model
changes), `maxTokens`, `queryInstruction`, `searchesBy` (`meaning`, or `words-only` while the gateway's answers
say it does not know the model, the state in which a search asks it nothing at all and the embedder waits its
longer pause), `unknownModel` (what such an answer said about the model, or null while the gateway knows it)
and `lastError` (why the last ask of the gateway failed, or null); and `reranker`: `address`, `keyFile` and
`model`, each null where the configuration names none, `rerankedAsks` and `unrerankedAsks` (the recalls since
the service started with rows past the threshold that the reranker ranked, and that the threshold alone cut),
and `lastError` (why the last ask of the reranker failed, or null); and `recall`, how the turns' and steps'
recalls that ended in the last quarter hour went: `recalls`, `late` (past `recall_ms` or answered short), `unranked`,
`wordsOnly`, `read` and `unread` (the readings after an answer that ended in that time, judged and not),
`state` and `longest`, null where none ended, else the slowest one's `totalMs`, `cut`,
`readingMs`, `embeddingMs`, `rankingMs` and `choosingMs` (`docs/design.md`, 「Recall」). The service is ready
where its database answers. `rules` leaves out `recall_times_days`, `answer_reserve_ms`, `short_before_ms`,
`answer_before_ms`, `rank_rows`, `rank_turn`, `reads_waiting`, `read_keep_ms`, `read_wait_ms` and `read_retry_ms`, which a client of an earlier release would refuse.
The Rust client reads `rules` whatever its shape, so the rest of the answer is read where a setting is added,
removed or renamed.

## Events

`GET /events` is the brain's one stream: server-sent events, each with the `event` field its kind and the
`id` field its number, and `data` `{"id", "kind", "at", "data"}`, the inner `data` being the member as a
`GET` answers it, or its key alone for a deletion. A reader asking `Accept: application/json` reads the same
events as a page instead.

- **Narrowing:** `kinds`, a comma-separated list of kinds; `scope`, `brain:<id>`, the events of that brain's
  members.
- **Resuming:** `Last-Event-ID` or `after`. The brain keeps seven days of events; a resume from before the
  oldest it keeps is answered 410 `gone`, and the reader reads the collections again.
- **Keeping the stream open:** a comment line every fifteen seconds. The stream ends when the service is
  stopped, and the reader resumes from its last event once the service answers again.

| Kind | When | `data` |
|---|---|---|
| `brain.created` | a brain is made | the brain |
| `brain.deleted` | a brain is let go of | `{"id"}` |
| `brain.injected` | a brain file was read into a brain | what the injection came to |
| `subject.created` | a subject is made | the subject |
| `subject.changed` | a subject's description changes, or its key or the memories linked to it by a room's move (「Moving a room」) | the subject |
| `layer.changed` | a layer is added or changed | the layer |
| `memory.written` | a version of a memory is written, first or superseding | the memory, its `supersedes` naming the rows it replaced; each replaced row's `memory.moved`, with its words and its `supersededBy`, stands just before it in the same transaction, so a reader sees the old and the new words without reading either row |
| `memory.moved` | a memory's status moves | the memory |
| `memory.marked` | a live memory's fix is set or lifted where it stands (「Memories」) | the memory |

## Brains

A brain is `id`, `kind`, `accountKey`, `agentKey`, `name`, `listed` and `createdAt`. `kind` is `agent`, an agent's
brain, or `org`, a unit's of an organisation, its `accountKey` the company's and its `agentKey` the unit's
(`docs/design.md`, 「Org brains」); it is set when the brain is made and never changes. `accountKey` and
`agentKey` are strings the caller gives, 1 to 200 characters with no control character, and one pair of them
names at most one brain, whatever its kind.

| Route | Does | Answers |
|---|---|---|
| `GET /brains` | lists brains by `kind`, `accountKey` and `agentKey`; an unlisted brain is answered only where `agentKey` is given | 200, a page |
| `POST /brains` | makes one: `accountKey`, `agentKey`, `kind` (`agent` where none is given), `name` (the agent's key where none is given), `listed` (true where none is given); a brain of the kind `agent` is given a row of every held memory that stands (`docs/design.md`, 「What a holder leaves」), each carrying its holder's key, type, words, subjects, conditions, importance and labels, and written by the holder that left it | 201, the brain; 409 `conflict` where a brain stands at the pair of keys already |
| `GET /org-topics` | what stands for a member of an organisation (`docs/design.md`, 「Org brains」): `brainIds`, the org brains of the member's units, comma-separated, the farthest first (one to 50, none twice); `audience`, `internal` (where none is given) or `external`, for a room where someone outside the company sits, which leaves the internal-only rows out | 200, a list; 400 for a brain named twice or one that is no org brain; 404 for a brain that does not stand |
| `GET /brains/{brainId}` | reads one | 200; 404 |
| `DELETE /brains/{brainId}` | lets it go whole, with everything it held | 200, the brain as it stood; 404 |

`GET /org-topics` answers one item a topic: `topic`, the key of the subject of type `topic`; `brainId`, the
brain whose memories stand for it, the first among those named holding a locked memory of it, else the last
holding one; `locked`, whether that brain's memories of it are locked; and `memories`, those memories, by
importance, highest first, then by `validFrom` and `id`, latest first. A memory of a topic is an `active` row
linked to the topic's subject that is neither a `rumor` nor an `episode`. With `audience` `external`, the
internal-only memories are left out after each topic's brain is decided, and a topic left with none is not
answered. The items go by their brain's place among those named, the first first, then by topic; the read
records no use. The base, the org brain keyed `platform` and `platform` (`docs/design.md`, 「The base」), is named
first where it is read, as the farthest unit.

### Removing an account's or a unit's brains

A caller deleting an account or an organisation unit for good lets go of the brains keyed to it (`docs/design.md`,
「Whose a brain is」). The routes take the service's token, or the key of a unit that holds `brain/removal:*` (「Who may call」); the console's token is answered 403 `forbidden`. A key is 1 to 200 characters with no control character; any other is answered 400 `bad-request`.

| Route | Does | Answers |
|---|---|---|
| `GET /accounts/{accountKey}/removal` | counts what the removal below would let go of now, changing nothing | 200, `{"counts": {"brains", "memories"}}` |
| `DELETE /accounts/{accountKey}` | lets go of every brain of the kind `agent` keyed by the account, each whole, with a `brain.deleted` event each | 200, `{"removed": {"brains", "memories"}}` |
| `GET /org-units/{unitKey}/removal?company={companyKey}` | counts the org brain keyed by the company and the unit | 200, `{"counts": {"brains", "memories"}}` |
| `DELETE /org-units/{unitKey}?company={companyKey}` | lets go of that org brain whole | 200, `{"removed": {"brains", "memories"}}`; 409 `conflict` for the base's keys |

`brains` counts the brains and `memories` every memory row they hold, each version a row. A removal is the same
again where nothing stands: a second call answers zeros, so a removal broken half-way is finished by calling again.
An org brain's removal never reaches the base, whose keys are refused.

### Moving a room

A room whose number changed is moved in every brain, of either kind, with one call (`docs/design.md`, 「Rooms,
people and rules」). It takes the service's token, or the key of a unit that holds `brain/room:*` (「Who may call」); the console's
token is answered 403 `forbidden`.

| Route | Does | Answers |
|---|---|---|
| `POST /room-moves` | `fromRoomId`, `toRoomId`, `messages` (each `from` and `to`, how the room's message numbers changed; a number not listed keeps its value): everything naming the room `fromRoomId` names `toRoomId` | 200, `{"moved": {"subjects", "subjectLinks", "memories"}}`; 400 `bad-request` where the two rooms are one or `messages` gives one `from` twice |

- **`subjects`** counts the subjects of type `room` keyed `fromRoomId`. Each takes `toRoomId` as its key and keeps
  its `id`, or, where its brain holds that room's subject already, is merged into it and goes.
- **`subjectLinks`** counts the links of the merged subjects, each now the standing subject's, one a memory. The
  standing subject keeps its description, and takes the other's where it has none.
- **`memories`** counts the memories, every version of any status, whose labels changed: `room` and
  `chat_id` where the whole value is the room's number, kept a string or a number as it was; `path` where it
  begins `rooms/<fromRoomId>/`, that beginning alone; `scope` where the whole value is
  `[chat:<fromRoomId>]`; and `message_id`, by `messages`, where the memory's `chat_id` is the room. No other
  label changes, nor a memory's `key` or words.
- **A person is never moved.** A person's subject keyed by the same number stays as it is.
- **It is one transaction,** and called again it changes nothing and answers zeros. Where the new room had nothing
  of its own, the call with the rooms changed about and each pair of `messages` turned round puts everything back; a
  merge is not undone.
- **Each brain whose subject moved is told** by one `subject.changed`, of the subject that now stands for the room.
  The memories are told by no event of their own.
- The body is at most 16 MiB.

### Joining a person's keys

A person who is known by several keys is made one subject in every brain, of either kind, with one call
(`docs/design.md`, 「Rooms, people and rules」). It takes the service's token, or the key of a unit that holds
`brain/person:*` (「Who may call」); the console's token is answered 403 `forbidden`.

| Route | Does | Answers |
|---|---|---|
| `POST /person-joins` | `keys` (two to 50, none twice): the person subjects under any of them become one subject in each brain, found by all of them | 200, `{"joined": {"subjects", "subjectLinks", "keys"}}`; 400 `bad-request` for fewer than two keys, more than 50, one given twice or one that is no key |

- **In each brain holding a person subject under any of the keys,** the subject under the first key stands, else
  the oldest, and the others are merged into it as a room's move merges two rooms. It is found from then on by
  its own key, by every other key of the call and by every key of the subjects merged into it.
- **`subjects`** counts the subjects merged and gone, **`subjectLinks`** their links, each now the standing
  subject's, and **`keys`** the further keys recorded.
- **A brain holding none of the keys is left as it was.** A later call joins a subject made since.
- **It is one transaction,** and called again with nothing new it answers zeros. A join is not undone.
- **Each brain whose subject changed is told** by one `subject.changed`, of the subject that stands for the
  person.
- **A brain file carries a subject's own key alone,** so a brain injected from one is joined by the next call.

### Declarations and holders

A holder is a caller that leaves standing instructions in the brains its reach names, every agent's brain where it
names none (`docs/design.md`, 「What a
holder leaves」): its key is its own word for itself, 1 to 200 characters with no control character and no
whitespace, which the brain keeps and never reads. These routes take the service's token, or the key of a unit that holds
`brain/declaration:*`, for that unit's own set alone where it writes (「Who may call」); the console's token is
answered 403 `forbidden`.

| Route | Does | Answers |
|---|---|---|
| `POST /declarations` | stands a holder's whole set: `heldBy` and `memories` (1 to 100, each `key` (required, unique among the holder's), `type`, `text`, `actorName` (the holder's key where none), `subjects` (each `type` and `key`, made where none stands), `importance` (5 where none), `validFrom` (now where none), `recallCondition`, `releaseCondition`, `situations` and `matters` (each node's words), `always`, `labels`), and `within` where it names a reach: `{"accountKey"}`, every brain of the kind `agent` that account owns, or `{"accountKey", "agentKey"}` with `kind` `org`, that one org brain; with no `within`, every brain of the kind `agent`. A reach naming no brain that stands is refused 409 `conflict`. A declaration naming another reach than the holder's last closes, as `holder-withdrawn`, the rows standing in a brain the new reach leaves out. What stands for the key is made to stand as declared: an equal row is left, a missing one is written, and one the call no longer carries or that stands with other words is closed `invalidated`, its reason `holder-replaced` for a row the call rewrites and `holder-withdrawn` for one it leaves out | 201, the standing set; 200 the same where every declared row already stood as declared; 400 for a body that is not the shape the route takes; 409 `conflict` where no brain of the kind `agent` stands to hold it |
| `GET /declarations` | the holders that stand: each `heldBy`, `brains` (how many brains hold a live row of it) and `memories` (its live rows), by `q` (words the key holds), the key's own order | 200, a page |
| `GET /holders/{holderKey}/removal` | counts what the withdrawal below would close now, changing nothing | 200, `{"counts": {"brains", "memories"}}` |
| `DELETE /holders/{holderKey}` | withdraws the holder: every live row of that key in every brain is moved to `invalidated` with `validTo` and `supersededAt` the moment and the reason `holder-withdrawn`, and no other row is touched | 200, `{"closed": {"brains", "memories"}}`; 400 for a key that is no key; the same again where nothing stands |

A declared row is equal to a standing one where its `key`, `type`, `text`, subjects, `importance`,
`recallCondition`, `releaseCondition` and `labels` all match and, where it names `situations`, `matters` or `always`, the nodes declared before are the ones those words name; `validFrom` and the writer's name are not asked,
so a declaration repeated where nothing changed stands where it stands. The standing set the declaration
answers is what `GET /declarations` answers for that key, and `GET /memories` with `held=true` reads a brain's
held rows.

A row of a standing set answers `heldBy` with its holder's key. Every write that would change or close one is
refused 409 `conflict`, the sentence naming the holder: a version of it, a merge naming it, a move of its
status, a restoration of its lineage, a learning that strengthens or replaces it, and an injection that would
stand a row over its key. Its use is recorded as any other row's is.

**A service declares its set from its own repository through the brain's command.** `bmo-brain holder declare
<file>` reads a holder's set from a TOML file — `held_by`, the holder's key, and one `[[memory]]` table a row,
each `key`, `type`, `text`, and where given `recall_condition`, `importance`, `situations`, `matters` and `always`; a key stands once in a
brain across every holder, so a service keys its rows by its own name, `<service>.<word>` — and stands it with `POST
/declarations`; `bmo-brain holder withdraw <key>` withdraws the holder with `DELETE /holders/{holderKey}`. Both
reach the brain at the address and with the token the data root's `env/brain.env` holds, the file the tool reads
(「Its tool」), the data root `BMO_DATA_DIR` names or `~/.local/share/bmo/data`, and where neither `BMO_DATA_DIR`
nor `HOME` is set they say so and exit 1; where that file does not stand,
they say so and exit 0, so a deployment on a machine with no brain goes on; a file that stands but does not
read, or names no `BRAIN_ADDRESS` or no `BRAIN_TOKEN`, is refused naming what is missing and exits 1. A call
nothing answers, as while the brain restarts, is made again for up to 60 seconds before it is said and exits 1;
an answered one is not. Where a
holder's own key is read from `env/identity`, that key goes first and a refusal of 401 or 403 sends the call once
more under the file's token. A declaration no brain stands to hold
yet, which the brain answers 409, as on a machine just installed before its first agent's brain is made, is said
and exits 0 too: the service declares it again at its next deployment. Any other refusal of the brain is said and
exits 1. A service's deployment calls it from the brain's deploy tree, `~/.local/share/bmo-brain/deploy/bin/`,
once the service is up, and the service's removal withdraws its set the same way before the service goes: an
application's removal script, and for any other service a removal step its testbed declaration carries, which the
testbed's `deploy remove` runs; the brain's own deployment declares the brain's own set the same way, from its
`deploy/brain-holder.toml`.

Every route below stands under `/brains/{brainId}` and answers 404 `not-found` for a brain that does not
stand.

### Subjects

A subject is something a memory can be about: `id`, `brainId`, `type` (the caller's word for what it is),
`key` (the caller's identifier, unique within the brain and type), `description`, `name` and `createdAt`. A
subject is found by its type and key alone, its own key or one joined to it (「Joining a person's keys」), and
answers its own key whichever found it; a name is a memory of type `name` linked to it, and `name` is the text
of its newest `active` one, or null where it has none.

| Route | Does | Answers |
|---|---|---|
| `GET /subjects` | lists by `type`, `key`, `q` (words a key, the type, the description or the newest active `name` holds) and `ids` (comma-separated ids) | 200, a page |
| `POST /subjects` | `type`, `key`, `description`: makes the subject, or finds the one standing and sets its description where one is given | 201 where new, 200 where it stood |
| `GET /subjects/{subjectId}` | reads one | 200; 404 |
| `PATCH /subjects/{subjectId}` | sets `description` | 200; 404 |
| `GET /subjects/{subjectId}/sheet` | renders the subject's sheet (`docs/design.md`, 「A person is a subject」): its active `name` rows first, one line each as `- [#<id> name] <text>`, those linked to the room named ahead of those about no room, then its active facts, one line each as `- [#<id> since <date>] <text>`; `roomId`, a subject of type `room`, takes that room's names and facts in as well; `limit`, at least 1, renders every name and the first that many facts alone, the whole sheet where none is given | 200, `text/plain`; 400 for a `roomId` that is no room or a `limit` below 1; 404 |

A subject's sheet (`docs/design.md`, 「A person is a subject」) is its active `fact` memories that are about
no subject of type `room`, and, where `roomId` names a room, its active facts about that room as well. They
are ordered by importance, highest first, then by `validFrom`, latest first, then by `lastConfirmedAt`, latest
first and a fact never confirmed after the confirmed ones, then by `id`, highest first, and each is one line,
`- [#<id> since <date>] <text>`, the date the `validFrom`'s day in UTC; the lines are joined by a newline,
and a subject with no such fact renders as nothing. Nothing that changes between calls is in it, so the
same rows render as the same bytes.

### Layers

A layer is a heading in the brain's table of contents: `id`, `brainId`, `name` (unique within the brain),
`description`, `position` and `createdAt`. A brain's layers are listed by position.

| Route | Does | Answers |
|---|---|---|
| `GET /layers` | lists them, by `q` (words the name or the description holds) | 200, a page |
| `POST /layers` | `name`, `description`, `position` (after the last where none is given): makes the layer, or finds the one standing at its name | 201 where new, 200 where it stood |
| `GET /layers/{layerId}` | reads one | 200; 404 |
| `PATCH /layers/{layerId}` | sets `description` or `position` | 200; 404 |

### Memories

One row is one memory in one version: `id`, `brainId`, `key` (the caller's identifier, or null; unique among the
live rows of a brain; 1 to 200 characters with no control character and no whitespace, whether written or
injected), `type`, `text`, `layerId` (or null), `position`, `subjects` (each `id`, `type`, `key`), `status`,
`lineageId`, `supersededBy` (or null), `supersedes` (the ids of the rows this version replaced), `supersededAt`
(when the row stopped being current: the moment of the version, merge or move that closed it; null while current),
`validFrom`, `validTo` (or null), `recallCondition` (or null), `releaseCondition` (or null), `importance` (1 to
10), `useCount` (how often it was used: handed out, reported used, confirmed or read explicitly), `lastUsedAt`
(its latest use, or null), `lastConfirmedAt`, `consolidatedAt`, `actorName`, `reason` (why its status was moved,
as the mover said, or null), `pendingBy` (who held it back as `pending` while it was live, or null), `labels`, `locked`, `internalOnly`, `shared`, `heldBy` (the key of the holder that
left it, or null; 「Declarations and holders」), `fixed` (whether it may not be overwritten), `schedule` (the
promise it makes, absent where it makes none; 「Schedules」) and `createdAt`. A write that stores a schedule also
answers `reading`, the schedule read back.

`locked`, `internalOnly` and `shared` are an org memory's marks (`docs/design.md`, 「Org brains」): no lower unit
overrides its topic; it is kept from a room where someone outside the company sits; and it is a memory about a
person that may be known inside the organisation. A first version, a learning, a version and a merge may set
each; where none is given, a first version and a learning in an org brain are internal-only, not locked and not
shared, a version takes the marks of the version it supersedes, and a merge sets a mark where any merged row
carries it. In an agent's brain all three are false, and a write that sets one true is answered 400
`bad-request`. In an org brain a write whose memory links a subject of type `person` and is not `shared`, or is
`shared` and links none, is answered 400 `bad-request`.

`heldBy` stands only on a row a holder left, and `POST /declarations` alone gives it (`docs/design.md`, 「What a
holder leaves」): no first version, version, merge, move, restoration or learning names the field, and none
clears or changes it. While such a row stands, every write that would change or close it is answered 409
`conflict` naming its holder, and only its holder's next declaration or a withdrawal of its key ends it. Its
use is recorded as any other row's is, and a recall hands it out as 「Recall」 states.

`fixed` is whether the row may not be overwritten (`docs/design.md`, 「Versions」). A first version and a
learning take it, false where none is given, and `PUT /memories/{memoryId}/fixed` sets it on a live row. While a
row is fixed, a version, a merge, a move but a pending row's approval, a
learning that strengthens or replaces it and a brain file holding a live row of its key are answered 409
`conflict` naming the row, with nothing of the call written. Its
use and confirmations are recorded as any other row's are. `DELETE /memories/{memoryId}/fixed` lifts the fix, for
the console alone, by its token or its own key (「Who may call」): the service's token and any other key are 403
`forbidden`. A restored version is not fixed.

`standing` is who writes into an org brain, as the caller checked it: `head`, a head of the unit or a holder
of its grant to write org memory; `person`, the person the memory is about; or `member`, which a write that
names none is. A first version, a version, a merge, a move, a restoration, a fix and a learning take it. `person` is
taken as `head` where the memory written, or the row moved or restored, is `shared` and links one subject of
type `person` alone, and as `member` otherwise. A member's first version or learning is a proposal, written as a
`rumor` whatever its `type`, closing nothing: a learning's `replaces` closes nothing and its `strengthens` is
answered 403 `forbidden`, as a member's version, merge, move, restoration and fix are, a fix asked by a first
version or a learning among them. An agent's brain reads no
standing.

`recallCondition` is the situation in which the memory is needed and `releaseCondition` the situation that ends
it, each the writer's words and null where it carries none (`docs/design.md`, 「Recall」). Both are set by a
first version, a version, a merge and a learning, the version's taken from the version it supersedes where it
gives none; no route changes either on a row that stands. Both are optional: a memory that carries neither is
permanent, reached by its words and its subjects as every memory was.

`type` is the writer's word; the reserved ones are `episode`, `fact`, `rumor`, `situation`, `rule`, `name`,
`persona`, `lore` and `knowledge` (`docs/design.md`, 「Types」). `sheet` is no type: a first version, a
version, a merge or a learning that names it is answered 400 `bad-request`, as is a brain file holding a live
row of it, and a restoration whose closed row is a `sheet` is answered 409 `conflict`. The statuses and the
moves a caller's word may make:

| Status | Means | May move to |
|---|---|---|
| `active` | the memory holds | `pending` (a `rule` or a `situation` alone, with a `reason`; never a node, a fixed row or one a holder left), `done`, `invalidated`, `retracted` |
| `pending` | it waits for a person's approval | `active` (where `pendingBy` stands, by a person at the console alone), `done`, `invalidated`, `retracted` |
| `done` | what it asked is finished | none |
| `superseded` | a later version replaced it; set by a version alone | none |
| `invalidated` | it held and stopped holding | none |
| `retracted` | the speaker took it back: it was never so | none |

| Route | Does | Answers |
|---|---|---|
| `GET /memories` | lists by `type` and `status` (each one value or several, comma-separated), `excludeTypes` (comma-separated), `layerId`, `unfiled` (true for the rows in no layer), `subjectId`, `key`, `lineageId`, `ids` (comma-separated), `supersededBy` (comma-separated: the rows superseded by these), `held` (true for the rows a holder left, false for the brain's own), `label` (`key` or `key=value`), `q` (words the text holds), `situation` (words the `recallCondition` holds, or a phrasing of a situation node the row is tied to by `calls`; a first page by `q` with no `asOf` also takes the `vector_candidates` live rows that pass the other filters nearest the words in meaning, the two lists fused by Reciprocal Rank Fusion and the page cut at `limit`) and `asOf` (a moment: the rows that held then, `validFrom` at or before it and `validTo` after it or, with none, `supersededAt` after it or null, whatever their status now, never a `retracted` row), in the order `order` names; a list by `key`, `subjectId`, `type`, `q` or `situation` is an explicit read, which records a use of each live row of the page it answers unless `record` is false (true where none is given) | 200, a page |
| `POST /memories` | writes a first version: `type`, `text`, `actorName` required; `key`, `layerId`, `position`, `subjectIds`, `subjects` (each `type` and `key`, made where none stands), `importance` (5 where none), `validFrom` (now where none), `status` (`active` where none, or `pending`), `recallCondition`, `releaseCondition`, `labels`, `locked`, `internalOnly`, `fixed`, `standing`; where a live row holds the key and the new `validFrom` is earlier than its own, the row is written already superseded by it in its lineage, `validTo` its `validFrom`, with the reason `earlier-than-live` | 201, the memory; 409 `conflict` where a live row holds the key and the new `validFrom` is not earlier than its own |
| `GET /memories/{memoryId}` | reads one | 200; 404 |
| `PATCH /memories/{memoryId}` | moves its status: `status`, `actorName`, `standing`, `at` (when it stopped holding, now where none), `reason` (kept on the row moved; required for a move to `pending`, which sets `pendingBy` to the `actorName`; a move to `active` clears `pendingBy`, and a row closed while held back keeps it), `text` (for a move to `done`: the words it ended on, written as a new version that is then moved; for a move to `retracted`: what the speaker meant instead, written as a new active version, the row named retracted and pointing at it; each in one transaction); the row moved records the moment of the move as its `supersededAt` | 200, the row moved (for a retraction with `text`, the retracted row); 400 for `text` on another move, or a move to `pending` with no `reason`; 403 for the approval of a held-back row by any caller but the console, by its token or its own key (「Who may call」); 404; 409 for a move the table does not allow |
| `POST /memories/{memoryId}/restorations` | restores a closed lineage: the row named is the newest of a `done` or `invalidated` lineage, never a `retracted` one; `actorName` required, `standing`, `text` (the closed row's where none) and `labels` (the closed row's where none, replacing them whole); a new `active` version is written in the lineage, holding from now with no reason, or a `pending` one with its reason and `pendingBy` where the row was closed while held back, and the closed row stays as it was, its reason, `validTo` and `supersededAt` with it | 201, the new version; 404; 409 where the row is not the newest of its lineage, is not `done` or `invalidated`, or a live row holds its key |
| `POST /memories/{memoryId}/versions` | writes a new version over a live one: `actorName` required; `text`, `type`, `layerId` (a null takes it out of every layer), `position` (after the last of the layer it moves into, or of the unfiled, where it moves and none is given), `subjectIds` or `subjects` (replacing the subjects whole), `importance`, `validFrom`, `recallCondition`, `releaseCondition` (a null clears one), `labels`, `locked`, `internalOnly`, each taken from the old version where not given, and `standing` | 201, the new version, a held-back row's keeping its `reason` and `pendingBy`; the old is `superseded` with `validTo` the new one's `validFrom`; 409 over a row that is not live, and over a held-back one where `type` is no `rule` or `situation` |
| `POST /merges` | writes one row over several: `memoryIds` (two or more live rows), `type`, `text`, `actorName` required; `key`, `layerId`, `position`, `subjectIds` or `subjects` (the union of the merged rows' subjects where none is given), `importance` (the highest merged where none), `validFrom` (now where none), `recallCondition` and `releaseCondition` (the one the merged rows share where none is given), `labels`, `locked` and `internalOnly` (set where any merged row carries it, where none is given), `standing`; each merged row becomes `superseded` pointing at the new one | 201, the new row; 400; 404; 409 for a row that is not live or is `pending` |
| `PUT /memories/{memoryId}/fixed` | fixes a live row where it stands, writing no version: `actorName` required, `standing` | 200, the memory, as it stands where it is fixed already; 404; 409 for a row that is not live, one held back or one a holder left |
| `DELETE /memories/{memoryId}/fixed` | lifts a live row's fix, for the console alone | 200, the memory, as it stands where it is not fixed; 403; 404; 409 for a row that is not live or one a holder left |
| `GET /lineages/{lineageId}` | every version of a lineage, oldest first | 200, a list; 404 |
| `POST /hits` | records a hand-out, or the rows the agent used: `memoryIds`, `actorName`, `sessionKey` (which marks the rows for that session), `at`; a use of each row | 201, `recordedCount` |
| `POST /confirmations` | records confirmations: `memoryIds`, `actorName`, `at`; a use of each row and its `lastConfirmedAt` set, nothing else | 201, `recordedCount` |
| `GET /types` | the types in use, each `type`, `count` (its live memories, `active` and `pending`) and `reserved`, the reserved ones first then each by its name; a type with no live memory is in use only where it is reserved, with the count 0, and the closed rows of every type stay readable through `GET /memories` and `GET /tallies` by status; `q` (words the type holds) narrows it, `names` (the caller's names for the types, each `type=name`, comma-separated) makes a type match the words by the name the caller gives it as well as by its own word, so a screen finds a type by the name it shows, the names read only where `q` is given, and its `after` is the type the last page ended on | 200, a page |
| `GET /tallies` | the memories `GET /memories` would list under the same filters (paging and order aside), grouped `by` `status`, `type`, `layer` or `subject`: each group's `group` (the status, the type, or the layer's or subject's id in decimal; null for the rows in no layer or about no subject), `count`, `importance` and `useCount` (each the group's mean), `lastUsedAt` (the latest use among the group's rows, or null) and `latestValidFrom`, the largest groups first; a row about several subjects counts in each; `groups` (comma-separated) counts those groups alone, a status or a type by its word and a layer or a subject by its id, and counts the null group only where none is named | 200, a list |

`order` is a field the list is ordered by, `id` (where none is given), `position` (by layer position, then
`id`), `validFrom`, `importance`, `useCount` or `lastConfirmedAt` (a row never confirmed before every confirmed one), each ascending, or descending with a leading `-`; ties go by
`id` in the same direction.

A version keeps the use and the confirmation moment of the version it supersedes; a merge keeps the use of
the most used row it folds and the earliest confirmation; a new memory starts unused. Nothing fades: no
answer carries a strength, and a memory ends only by an event (`docs/design.md`, 「Use」).

### Nodes

A node is a memory with `node` true, of type `situation` or `matter` (`docs/design.md`, 「Nodes」). Every memory
answers `node` and `nodes`, the nodes it is tied to (each `id`, `type`, `text`, `relation`: `calls` or `ends`).
`GET /memories` and `GET /tallies` leave nodes out; `node=true` lists the nodes alone, `nodeId` the rows tied
to one, and `ends=true` the rows some node ends.

| Route | Does | Answers |
|---|---|---|
| `POST /nodes` | adds a node: `type`, `text` (at most 300 characters), `phrasings`, `actorName`, `standing` | 201, the node; 409 `conflict` where a node of the type says those words |
| `GET /nodes/{nodeId}/phrasings` | the ways a node is said | 200, a list of words |
| `POST /nodes/{nodeId}/phrasings` | adds one: `text` | 200, them all |
| `DELETE /nodes/{nodeId}/phrasings?text=` | takes one off; the node's own words stay | 200, those left |
| `POST /memories/{memoryId}/nodes` | ties a memory to a node: `nodeId`, `relation`, `standing` | 200, the memory; 409 where it is tied so already, is a node, or is held or fixed |
| `DELETE /memories/{memoryId}/nodes/{nodeId}?relation=` | unties it | 200, the memory; 404 where not tied so |

### Recall

`POST /recall` takes the turn: `room` (a subject by `type` and `key`), `speakers` (subjects), `words`,
`subjects` (what else the situation is about, such as its item and repository), `concepts` (phrases naming
what is being done, each matched to the concept of the same stems), `sessionKey`, `sessionOpenedAt`,
`budgetTokens` (the brain's own where none is given), `record` (true where none is given), `step` (false
where none is given), `only` (`instructions`: what holders left, `rule` and `situation` rows alone; `memories`:
everything else), `moment` (`message` or `step`, what the words are, told to the reading that follows; `step`
where none is given) and `explain` (400 unless `record` is false). It answers
`block`, the text the turn is handed; `chosen`, each `memoryId`, `type`, `part` (`core` or `searched`), `score`
(its relevance), `vectorSimilarity` (its cosine with the turn's words, or null where it was not among the
nearest), `activation` (its ACT-R activation, null for a core row), `rerankScore` (the reranker's score of it,
null where it was not reranked), `must` (owed to a named subject), `marked`, `read` (picked by the reading after an earlier ask of the session,
or, of an explained ask, after this one) and `tokenCount`; `tokenCount` and `budgetTokens`; and
`ending`, the ids of the chosen rows tied as ending to a node the turn matched, none of them closed; and with
`explain`, `explain`: `chosen` and `leftOut` (what the budget left out), each `memoryId`, `hops` (null where no
node or named subject leads to it) and `through`, nodes and subjects by `id`, `type`, `text`.

- **The core** is the room's active `situation` memories and the brain's live held rows (`heldBy` set), those
  tied to nodes where they attach, the instructions a matched node attaches, and the head of the sheet of
  everyone who spoke: the first facts `GET /subjects/{subjectId}/sheet` renders for each
  speaker with the turn's room as `roomId`, in its order, at most the rules' `core_fact_cap` of them per
  speaker, each a line of the block, and every held row by its holder's key and then its own, ahead of them.
  The room's `rule` memories stand in the searched part (below); a speaker's other facts and names are rows
  like any other, which reach the block only through it.
- **Every line of the core keeps the budget,** a marked one as well: a line that would carry the block
  past `budgetTokens` is left out. The searched part's chosen rows run within what the core and the owed rows
  left of the budget or within the rules' `searched_share` of it, whichever is more, so `tokenCount` may run
  past `budgetTokens`; where the words have a vector, the chosen rows have the whole of `budgetTokens` to
  themselves.
- **The searched part** is first every active `followup`, `promise`, `check` and `state` row about a named
  `item` subject and every active `rule` about a named `room` or `person` subject, `room` and `speakers` among
  them, a rule about a room only where one of its rooms is named, under no threshold and no budget; then the
  active rows whose activation is at least
  `actr_threshold`, among those holding one of the turn's stems or about a subject or concept it names, the
  `recall_nearest` rows nearest the turn's words by meaning, under no threshold, and the rows a personalized
  PageRank from both reaches across shared subjects. Where the words have a vector, at most `score_candidates`
  of them are scored (`docs/design.md`, 「Recall」), the reranker, where it answers in the recall's time, reading
  the first `rank_rows` of those, and they go by score, those at `recall_floor` or above and at most `recall_rows`; a choice's `score` is then that
  score. Where they have none, they are ordered by activation, then importance, then the latest use; where a
  reranker answers, the first `rerank_candidates` of them ordered by its scores instead and cut before the
  largest drop of at least `rerank_cliff`; and chosen by Maximal Marginal Relevance between that score, or the
  activation where not reranked, and the stem overlap with the rows already in, within the searched part's room
  (`docs/design.md`, 「Recall」). A `persona` or `episode` row, a `pending` row, and a row written after
  `sessionOpenedAt` are never in it. Any other choice's `score` is its relevance, a core row's as well.
- **A row's `recallCondition` is words a turn may say.** Where the turn's words hold at least the rules'
  `condition_share` of a row's `recallCondition`, that situation is said: the row is a candidate of the searched
  part and its relevance is ln N for the N live memories of the brain, the most a cue set gives. A row whose
  condition the turn does not say, or which carries none, is reached by its stems and its subjects.
- **A `step` ask is the searched part** and, of the core, the instructions its words match by their nodes; a row
  already handed to `sessionKey` is left out rather than marked.
- **Recall closes no row.** A `releaseCondition` is words kept on the row. A row of `ending` carries
  `(may have ended: check, then close it)` on its line.
- **Nodes** (`docs/design.md`, 「Recall」): rows tied to a matched node are candidates, grouped by the kinds
  matched and the steps from them; an instruction tied to nodes attaches by them.
- **A row handed to the session before** in the same version is marked: its line carries its id and no
  words. With `record` true, a use of each row handed out is recorded and it is marked for `sessionKey`.
- **A line** is `- [#<id> <type> since <date>] <text>`, `until <date>` following the first date where the row
  has a `validTo`, a `rumor` prefixed `heard:`; a row whose predecessor was superseded within the brain's
  previous-value window carries `(before, until <date>: <text>)`, and one whose predecessor was retracted
  within it `(before, retracted: <text>)`.

`POST /folds` takes `sessionKey` and clears that session's marks, answering `clearedCount`.

### Writing

The agent writes its memories as it reads (`docs/design.md`, 「Writing」); these routes are the judgement's
material and its mechanics.

| Route | Does | Answers |
|---|---|---|
| `POST /similar` | `text`, `subjects` (each `type` and `key`), `limit` (10 where none, at most 50), `asOf` (a moment: the rows that held then, as `GET /memories` reads it, in place of the live ones, searched by words alone): the live memories most like the candidate, neither an `episode` nor a `persona`: those about one of its subjects or holding one of its stems, ranked by the relevance recall reckons with the candidate's stems and subjects as the cues, and the `vector_candidates` nearest its text in meaning, the two lists fused by Reciprocal Rank Fusion and ordered by the fused score, then by `id`, highest first; beside them the nodes nearest the candidate, at most 8 | 200, `memories` and `nodes` (each `id`, `type`, `text`) |
| `POST /learnings` | a learning applied whole in one transaction: `type`, `text`, `subjects`, `importance`, `source` (`own`, `owner`, `told`, `inferred`), `confirms` (ids confirmed), `strengthens` (an id given a new version with the text), `replaces` (ids invalidated, unless the source is heard), `grounds` (episode ids linked as subjects of type `episode`), `situations`, `matters`, `ends` (each a node: `id`, or `text` with `phrasings` and `new`), `concepts` (phrases, each a matter; 400 for one holding no word to key it by), a strengthening keeping the ties of each kind it names none of, `validFrom` (when it began holding; now where none), `key`, `layerId`, `recallCondition`, `releaseCondition`, `fixed` (of the row written), `sessionKey` (the row written is marked as handed to it), `probe` (words asked of the brain once the row stands: a recall by stems and subjects alone that ends, uses and counts nothing), `actorName`, `labels`, `locked`, `internalOnly`, `standing`; where the new row's `validFrom` is earlier than that of every row it would close, the one it strengthens or all it replaces, it closes none and is written already superseded by the one of them that began first, `validTo` that row's `validFrom`, with the reason `earlier-than-live` | 201: `confirmedCount`, `invalidatedIds`, `written` (the version written, or null where the learning only confirms), `versioned`, `probe` (`found`, and `rank`, the row's place from one among those chosen; null where none was asked or no row written; a probe that fails leaves the learning written and answered, `found` false with `error` saying why, and is logged), `relatedOrders` (where the row written is an `active` `rule` or `situation` of the source `owner`: the live orders on its topic about the same person or room, whatever their source, closest first and at most 20, without the rows the learning names, each the memory with `givenAt` and `wordings` as `GET /conflicts` answers them; an empty list otherwise, or where they could not be read, which is logged); 400 for a ground that is no episode; 409 where `strengthens` names a row that is not live, or `strengthens` or `replaces` a fixed one, or where `strengthens` names a held-back one and the `source` is `owner`, the learning is `fixed` or its row would be no `rule` or `situation`; 409 `similar-node` with `nodes` where a node it would make is near one that stands and is not said to be `new`, nothing written |
| `GET /unconsolidated` | the active `episode` rows not yet consolidated, in priority order (`docs/design.md`, 「Consolidation」), the first `limit` of them (60 where none, at most 500); each the memory with `priority` (gain × (1 + need)), `gain` (importance × (1 + novelty), novelty one less the greatest share of the episode's stems a live row of its subjects holds), `need` and `taggedBy` (the tag it was read out after, or null) beside it | 200, a list |
| `GET /consolidation` | the consolidation state, the same numbers a recall answers reckoned the same way, nothing recorded: `unconsolidatedImportance` (the sum of the importance of the unconsolidated episodes), `unconsolidatedCount` (how many they are), `threshold` (the rules' `consolidation_threshold`) and `consolidationDue` (whether the sum has reached it); asked with `since` (a moment), also `writtenSince`, how many rows of the brain, of any type and status, were written after it | 200; 400 for a `since` that is no moment; 404 |
| `POST /consolidated` | `episodeIds`: marks them consolidated | 200, `recordedCount` |

A `told` or `inferred` learning of type `fact` is written as a `rumor`, and replaces nothing. Its `source` is
kept in the row's labels. The recall answer carries `unconsolidatedImportance`, the sum of the importance of
the unconsolidated episodes, and `consolidationDue`, whether it has reached the brain's threshold.

The skill ships the discipline a chat agent's system prompt carries, `skills/brain-harness/every-turn.md`: a
short text saying to follow the recall and what a tool's first call hands, to look up what the recall does not
hold, to write what it learns in the turn, and never to speak of the brain in a room. How each kind of memory is
written is the tool's manual (「Its tool」), never the discipline.

### Shared reading

What an agent paired with this brain's agent is handed of it (`docs/design.md`, 「Shared reading」). `{brainId}`
is the brain read; `room` is the room's key, left out in no room. Nothing is recorded in the brain read.

| Route | Does | Answers |
|---|---|---|
| `GET /shared/memories` | `GET /memories` over the shared rows, with `room` beside its filters and `record` ignored | 200, a page; 400 for `asOf`; 404 |
| `POST /shared/similar` | `POST /similar` over the shared rows, with `room` beside its fields | 200, a list; 400 for `asOf`; 404 |
| `POST /shared/recall` | `POST /recall` over the shared rows, its `room` read from the ask, with `readerBrainId`, the brain of the agent whose turn it is: the searched part alone, a row already handed to the reader's `sessionKey` left out; with `record` true the rows are marked for that session under the reader, and no row's use is recorded | 200, as `POST /recall` with `released` empty, `unconsolidatedImportance` 0 and `consolidationDue` false; 404 for either brain |

### Sleep

The agent's sleep (`docs/design.md`, 「Sleep」) reads the consolidation state with `since`, the unconsolidated
episodes, the memories, the order conflict candidates and the duplicate candidates, and writes through the learnings, the merges and the moves
above; its summary is a `reflection` written with the label `sleep` set to the date. Its own routes:

| Route | Does | Answers |
|---|---|---|
| `GET /conflicts` | the order conflict candidates (`docs/design.md`, 「Order conflict candidates」), the `reopened` first and then closest first, the first `limit` of them (50 where none, at most 500), each `first` and `second` (the two memories, the one given first first, each with `givenAt`, when its first wording began to hold, and `wordings`, each `at` (when it began to hold, as its writer dated it), `writtenAt` (when the brain wrote it down) and `text`, oldest first, the first and the newest nine), `subjectIds`, `vectorSimilarity`, `wordShare` and `reopened` (their owner was told of the pair and it has changed since); a settled pair is left out. With `verdict`, `together` or `told`, the pairs settled so whose orders are both live, closest first, in place of those | 200, a list; 400 for a `limit` out of its bounds or another `verdict`; 404 |
| `POST /conflicts/settled` | `pairs`, each two memory ids, and `verdict`: `together` (both can be kept) or `told` (they contradict and their owner was told). No later reading of the order conflict candidates offers them while neither changes; a `told` pair comes back `reopened` once its held-back order is approved, a fix on either is lifted or either is followed by a new row: a version, a change of its schedule among them, a merge, a restoration, a brain file's row of its key, a learning that names it under `replaces` or its holder's declaration in other words. The duplicate candidates are not changed. A pair that is not two rows of this brain is passed over | 200, `recordedCount`; 400 for another `verdict`; 404; 409 `conflict`, nothing recorded, where a pair is `told` and one of its orders is no longer live, the `error` naming its status always and the row that follows it only where one is recorded (after a version, a merge or a retraction with `text`; an order closed by `replaces`, `done` or `invalidated` names none), or neither is held back or fixed |
| `GET /duplicates` | the duplicate candidates (`docs/design.md`, 「Duplicate candidates」), closest first, the first `limit` of them (50 where none, at most 500): each `first` and `second` (the two memories, the older first), `subjectIds` (the subjects they share), `vectorSimilarity` (their cosine, or null where either holds no vector of the current model) and `wordShare` (the Jaccard overlap of their stems); a pair a tending left open stands first with `open` true, and one it judged apart is left out | 200, a list; 400 for a `limit` out of its bounds; 404 |
| `POST /duplicates/apart` | `pairs`, each two memory ids, judged to say different things: no later reading of the duplicate candidates offers them. A pair that is not two rows of this brain is passed over | 200, `recordedCount`; 404 |
| `POST /tending` | starts a tending (`docs/design.md`, 「Tending」) behind the answer, or goes on with one cut off; with one running it answers that one | 200, the state; 404; 409 where no `[classifier]` or `[embedding]` is named |
| `GET /tending` | the latest tending: `running`, `startedAt`, `endedAt`, `counts` (`tied`, `merged` (rows merged away), `open` and `apart` (pairs), `checked` (asks), `needed`, `mended`, `unreached`, `failed`), `left` (`untied`, `uncompared`, `unchecked`) and `error` (the last failure) | 200; 404 |

### Misses

A similar ask with words, and the first page of a memory list by `q` that records uses, is an ask by words: it
counts as an ask of the brain, and where it answers no row as a miss, kept as a row (`docs/design.md`, 「What the
brain counts」). An ask with no words counts as neither.

| Route | Does | Answers |
|---|---|---|
| `GET /misses` | the brain's kept misses, newest first, paged by `after` (the last `id` seen) and `limit`: each `id`, `brainId`, `at`, `route` (`similar` or `memories`), `words` (as asked) and `stems` (the stems they became) | 200, a page; 404 |

### Persona

`GET /persona` answers `text/plain`: the active `persona` memories in their layers' order and their own
position, joined by a blank line, with nothing that changes between calls. `layers` (comma-separated layer
names) narrows the rendering to those layers' pieces in the same order, so a caller that builds a prompt
takes the base layer alone; a named layer that does not stand is 404.

### Schedules

A first version, a learning and a version take `schedule` (`docs/openapi.json`, `Schedule`); a version keeps
the one it is written over unless it names one, and `null` removes it. A merge carries the one promise among
its rows and is 409 `conflict` with two or more. A learning that only confirms takes none, 400 `bad-request`.
An org brain's write of one, a `near` rule naming a memory or an anchor that does not stand, or an unreadable
schedule is 400 `bad-request`; a country whose public holidays nothing knows is 400 `holidays-unknown`.

| Route | Does | Answers |
|---|---|---|
| `GET /brains/{brainId}/schedules` | the brain's promises, the next to ring first | 200, a page |
| `GET /brains/{brainId}/memories/{memoryId}/schedule` | one promise: its schedule, standing, next turn, reading and latest tellings | 200; 404 where the memory holds none |
| `PATCH …/schedule` | `action` `skip`, `move` (`to`), `pause` (`until`), `resume` or `done`, by `actorName`; `turn` names the turn skipped or moved, else the next. Every change but `done` of an open turn writes a new version. A pause rings no turn that falls in it, save that a signal told late, in one with an `until` or before it was set, rings once as it ends, or after its `offset` where that is later; with a `shift`, an end on a day off waits for the next working day | 200, the status with the live `memoryId`; 409 where there is nothing to do it to |
| `POST /schedule-previews` | a schedule, with `brainId` for a `near` rule's memory, read without being stored | 200, `words`, the next five `turns` and what stands `then` |
| `PUT /holidays/{country}/{year}` | tables a year's public holidays in place of the computed ones and reckons the promises that read them | 200 |
| `POST /signals` | `{id, event, subjects, at, agent?}`: something that happened; one id is taken once. One told after a promise was read past its `at` rings no sooner than it is told, or a whole `offset` after that with a `count` or `unless`, and in a pause with an end, or where one set later covers its turn, as that ends, or after its `offset` where that is later; with a `shift`, a telling or an end on a day off waits for the next working day | 200, `new` |
| `PUT /anchors/{unit}/{key}` | a time a unit keeps: a `schedule` of no `near` or `on` rule, and how long it `lasts`; promises near it follow it. A key writes its own unit's alone | 200; 403 for another unit's |
| `DELETE /anchors/{unit}/{key}` | removes it | 200, `removed` |

The telling of a turn is a `POST /instructions` to the receiver: `agentName` the brain's `agentKey`, `sort`
`reminder`, `cause` `reply`, `publisher` `brain`, `kind` `schedule:<line>:<turn>:<nth>`, `once` true, `room`
where the schedule comes to one, and the words, which open `PROMISE DUE.`

### Brain files

| Route | Does | Answers |
|---|---|---|
| `GET /export` | the brain, or the layers `layers` names (comma-separated) with the subjects, live rows and nodes they hold or tie to, as a brain file; the held rows a holder left are not written into it | 200, `application/vnd.sqlite3`; 404 for a layer that does not stand |
| `POST /injections` | reads the brain file in the body (`application/vnd.sqlite3`) into the brain: a layer is reused by its name, a subject by its type and key, a live row whose key a live row of the brain holds supersedes it unless it is the same, every other live row is added; nothing is overwritten; passed over are a pending row whose key an active row holds, a row that would be held back and is no `rule` or `situation`, and a row in the words of an order the brain holds back, unless the live row of its key says the same already; a schedule's `near` rule on a row passed over stands near the row of the brain that says the same once the file is read in, and is left out where none does; a live row written over keeps the schedule it has where a `near` rule of the file's is left out, would lead back to the row itself, or would newly stand near a row that waits for approval, that stands for one passed over whose key no live row holds in the same words, or that has a rule in the file which is left out or stands near such a row, whether the file adds that row or it stands already, and where a row near such a one already would be taken off a live one; else the file's schedule is taken (`docs/design.md`, 「Export and injection」) | 201, `subjectsAdded`, `layersAdded`, `memoriesAdded`, `memoriesSuperseded`, `memoriesPassedOver`; 400 for a body that is no brain file, of another shape, holding a live row whose key is no key or whose type is `sheet`, or, read into an org brain, holding a live row that links a subject of type `person` and is not shared, or is shared and links none; nothing of such a file is read in; 409 `conflict` where a live row of the brain holds a key a row of the file holds and is held by a holder, naming that holder, or is fixed; nothing of such a file is read in |

The file is a SQLite database of the tables `brain_file` (`shape`, `exported_at`, `name`), `subjects`,
`layers`, `memories`, `memory_subjects`, `memory_links` and `node_phrasings`, its ids local to the file; this
brain writes shape 9 and reads shapes 1 to 9, a file of shape 1 to 8 holding neither a row's `reason` nor its `pendingBy`, a file of shape 1 to 7 no schedule, a file of shape 1 to 6 no node, a shape-1 file's rows carrying no condition, a file of shape 1 or 2 a storage strength, which
is not read, a file of shape 1 to 3 no mark, a file of shape 4 no `shared` mark and a file of shape 1 to 5 no
`fixed` flag, its rows read unfixed. A fixed row of a file is fixed in either kind of brain, and supersedes an
unfixed live row of its key even where the two are otherwise the same. Read into an agent's brain,
a row's marks are false; read into an org brain, a row of a file with no marks is internal-only, not locked and
not shared, and a row of a shape-4 file is not shared.

## The console bundle

The brain's screen (`docs/design.md`, 「The screen」) is a console bundle under bmo-ui's console plugin
contract, bmo-ui's `docs/console-bundles.md`, which is the one statement of the manifest, the bundle, the
layer, the roles and the guard; this section names only the parts of it the brain uses and what the brain
adds. The screen is built from `client/` on the bmo-ui release vendored under `client/vendor/`, with the
layer's own bundle build.

| Route | Answers |
|---|---|
| `GET /console-manifest` | 200, the manifest |
| `GET /console-bundle/words` | 200, the bundle's words |
| `GET /console-bundle/{file}` | 200, the module or the stylesheet the manifest names |

- **The manifest's `layer` and `layerUses`** are read from the `layer.json` the bundle build writes beside the
  module: the release the bundle was built on, and what of bmo-ui it uses, which a console attaches a bundle built
  on another release by (bmo-ui's `docs/console-bundles.md`, "A console attaches a bundle it can run"); a file that
  names no uses leaves `layerUses` out.
- **What the brain's manifest names:** the bundle and service `brain`, its menu title `brain.title.screen`,
  its entry in the sidebar section `administration`, among the services an administrator runs the system
  with, its screens under `/brain`, the role `administrator` with no owner key, the event stream read, the
  API prefix `/`, the layer the build wrote beside the module, and under `calls` the services the configuration's
  `[console] calls` names. The brain names no service itself: which service the screen translates through
  is the console's setting, and the deployment names that service here so the console relays the screen's
  calls to it. Of the contract's optional parts it uses the translator and the title bar, and no share page,
  sidebar count, relayed route or notice kind.
- **The bundle folder** the configuration names holds what the build of `client/` writes: the module, its
  stylesheet, its words and the layer file, read when the service starts. The module and the stylesheet are
  answered under a name carrying the first sixteen hexadecimal digits of the SHA-256 of their bytes. Where the
  folder holds no module, no words or no layer, every route of this section is `not-found`, so a console
  leaves the brain out.
- **Which token reaches what.** The console's token reaches the routes of this section, as the contract asks,
  and so does the key of a unit that holds `viewer` on `brain/console:bundle`, the console's own; the
  service's token is refused there 401 `unauthorized`. The console's token reaches the routes the screen uses
  where the `Owner-Role` header allows `administrator`, and no other route. A console calling under its key is
  judged by its relations alone (「Who may call」), and its own relay holds the reader to the manifest's role. The OpenAPI document
  states each route's reach for the console's token under `x-console`, `open`, `screen` or `closed`, and marks
  the routes the service's token does not reach with `x-console-only`.
- **The routes the screen uses:** `GET /brains` and `GET /brains/{brainId}`; under a brain, the reads of subjects
  and a subject's sheet, layers, memories, lineages, types and tallies, the persona and the export; the writes of
  subjects, layers, memories, versions, moves, restorations, fixes and their lifting, confirmations and learnings, and the similar ask,
  each in an agent's brain alone, since the screen shows an org brain read-only (`docs/design.md`, 「The
  screen」); and `GET /events`.

## Who may call

- **The brain's design is `relations.toml`,** at the repository's root and compiled into the binary: each
  `[[relation]]` is a unit that calls the brain, the relation it holds and why, or a `# no relation:` comment for an
  access that is not between two units of the platform. The service declares it on the account service in the
  background as it starts, under its key (`env/identity/brain.token` of the data root, made by the `identity`
  deploy step), asking again every five seconds while the account service does not answer, and logs a refusal once. A
  brain with no account service named declares nothing and takes the tokens alone.
- **A bearer that is neither token is a key.** The brain asks the account service whether the unit the key belongs
  to holds the relation the route asks on the object of the route's kind, and answers 403 `forbidden` where it holds
  nothing or the key is unknown, and 500 `failed` where the account service does not answer. A read asks `viewer`, any
  other method `editor`. The objects are `brain/brain:<id>` under `/brains/{brainId}`, `brain/brain:*` for the
  brains' lists and `/org-topics`, `brain/removal:*` for `/accounts` and `/org-units`, `brain/room:*` for
  `/room-moves`, `brain/person:*` for `/person-joins`, `brain/holiday:*` for `/holidays`, `brain/signal:*` for `/signals`, `brain/anchor:*` for `/anchors`, `brain/declaration:*` for `/declarations` and `/holders`,
  `brain/stream:events` for `/events`, `brain/console:bundle` for the console bundle's files and `brain/health:root`
  for `/health`.
- **The console alone lifts a memory's fix:** `DELETE /brains/{brainId}/memories/{memoryId}/fixed` asks a key
  `viewer` on `brain/console:bundle`, which the console's own key holds, and is 403 `forbidden` to every other
  key and to the service's token (「Memories」).
- **The console alone approves an order held back:** a move to `active` of a row with a `pendingBy` asks a key the
  same, beside the `editor` every write asks, and is 403 `forbidden` to every other key and to the service's token.
- **A key declares its own unit's set alone:** `POST /declarations` with another `heldBy`, and `DELETE
  /holders/{holderKey}` for another key, are 403 `forbidden`. The `holder` commands present the key of the holder's
  own unit where the data root holds one, else the token of `env/brain.env`.

## Declaring the chain's kinds

`bmo-brain --config <file> chain declare` declares the brain's two kinds of the delegation chain, `brain.global`
and `brain.organisation` (`docs/design.md`, 「The layers a reading takes」), on the account service with `PUT
/chain/kinds/{key}` and `declaredBy` `brain` (bmo-web's `docs/accounts.md`, 「A setting kind」), prints one line a
kind, `declared <key>`, and ends 0; the first refusal ends it 1, saying the status and the account service's
words. Each is a flag, `narrowing`, true by default, with rules, at the levels `platform` and `unit`, written by
`manage`. The account service is the one `WEB_ADDRESS` names with the token `WEB_TOKEN`, or the file
`WEB_TOKEN_FILE` names, each read from the command's environment and else from `env/web.env` under the
configuration's data root, a file of `KEY=VALUE` lines whose value stands verbatim after its first `=`. Where it
names an address but neither token variable, it is refused naming both and ends 1. Where
neither names an address, it declares nothing, says so and ends 0, as a deployment with no account service
resolves every kind to its default. The brain's own key goes beside the token in `Caller-Key`, where the data
root holds one. A deployment runs it after the service is up.

## Raising candidates

`bmo-brain --config <file> base candidates --from <brainId> [--pass-over-types <types>] [--pass-over-keys
<prefixes>] [--limit <n>] [--dry-run]` reads the database the configuration names, not the routes, and raises the
candidates of the base from the source brain named (`docs/design.md`, 「Raising a memory to the base」).

- **What it reads:** the source's live `tip`, `check` and `knowledge` memories, oldest first, at most `--limit`
  of them where it is given. A memory is passed over where it links a subject of type `person` or `room`, or of a
  type `--pass-over-types` names (comma-separated), or a subject whose key begins with a prefix
  `--pass-over-keys` names (comma-separated, case set aside), and where a row of the base, under any status,
  already names its lineage as its source's.
- **What it asks:** each memory left goes to the classifier (「Configuration」) as one chat completion, the
  question in the system message and the memory's type, words and recall condition as the user's, and is a
  candidate where the answer's first word is `yes`. An ask that fails, or an answer that is neither yes nor no,
  leaves the memory unjudged, counted, for a later run. Without a classifier, nothing is judged and every memory
  left is counted as unjudged.
- **What it writes:** the base where none stands, kind `org`, both keys `platform`, named `base`; then each
  candidate as a first version there, `pending`, its source's type, text, conditions and importance, its subjects
  but the `episode` ones, the labels `sourceBrainId`, `sourceMemoryId`, `sourceLineageId`, `candidateModel` and
  `candidateReason` (the model's sentence), not locked, not internal-only and not shared, under the standing
  `head` and the `actorName` `base-review`. Each candidate is its own transaction.
- **What it prints:** ids and counts alone, never a text. A line per candidate, `candidate <source id> base
  <base id or ->`, then one line of counts, `considered <n> person-or-room <n> type <n> key <n> raised <n> judged
  <n> fits <n> does-not-fit <n> unjudged <n> written <n>`, and a line per subject type that passed a memory
  over, `passed-over <type> <n>`. `--dry-run` asks the classifier and prints the same, and writes nothing; with
  `--limit` it judges that many alone.

## Moving memories onto nodes

`bmo-brain --config <file> nodes propose --brain <id>|--every-brain [--limit <n>] [--self <person key>]… --out <file>`
writes a proposal with the `[classifier]` model, whose `key_file` holds a key the gateway answers that model to (a
model filed to an account answers that account's call key alone). `--self` names a person who is the agent itself; it
may be repeated and goes with `--brain` only. `nodes apply <file>` applies the proposal and `nodes undo <run>` takes
a run back (docs/design.md, 「Moving memories onto nodes」), a tending's `tending-<id>` among them. Each prints
counts.

## Its tool

The tool host serves the brain's tool, `tools/brain/`, to a chat agent's session: `tool.toml` declares its
entries in the `bmo` namespace, each for a session holding the `room.chat` capability, and the executable
`brain-tool` answers one call handed on standard input with one tool result on standard output, as the tool
host's call protocol states.

- **A run that works for a chat agent reads its brain and writes its lessons** through the narrower form the
  `brain.lessons` capability holds of four entries: `brain_list` without `order` or `after`, `brain_similar` whole,
  `brain_recall` without `explain`, and `brain_learn` without `room`, `grounds`, `validFrom` or `fixed`, since such a run stands in no room,
  keeps no episode of its own and fixes no row. It gives no `schedule` and holds no `brain_schedule`: a run promises nothing in another's room.
- **A chat agent's sleep is a turn of the chat agent's own** (`docs/design.md`, 「Sleep」), outside every room: it
  reads and writes through the same entries, `brain_conflicts`, `brain_settled`, `brain_duplicates` and `brain_merge` among them, and since it
  stands in no room a learning links none unless it names one.

- **It finds the brain** by `BRAIN_ADDRESS` and `BRAIN_TOKEN` in its own environment, else in `env/brain.env`
  under the data root the record's `BMO_DATA_DIR` names, else the deployment's conventional data root under
  the home the host passes through, which `bmo-brain --config <file> tool-env` writes
  from the configuration before a deployment flips. A call that finds either value nowhere is refused naming
  it, and naming `BMO_DATA_DIR` and `HOME` where neither is set.
- **It calls under the agency unit's key.** A session of the tool host is a process of agency, so the tool presents
  the key in `env/identity/agency.token` of that data root as the bearer, which the `service:agency` relation on
  `brain/brain:*` admits; where the file stands not, it presents the token above. Where the brain refuses the key
  with 401 or 403 and a token is named, the call goes once more under that token, whose answer stands; no call is
  made a third time.
- **It finds the agent's brain** by `BMO_BRAIN_AGENT` in the record's variables, the chat agent a run works for
  where its record names one, else the run's agent, `BMO_RUN_AGENT`, else the record's holder: the one brain of
  the kind `agent` registered for that agent key, so an org brain never stands for an agent. A run that works for
  a chat agent, a session holding `brain.lessons` and not `room.chat`, has no brain of its own: it finds the brain
  `BMO_BRAIN_AGENT` names alone, which for a job's turn is the supervisor that ordered the job, and where its
  record names none every call is refused, saying the run works for no chat agent. The run's room,
  `BMO_RUN_CHAT`, is the room a write links where the call names none; a call's own `room` is a string or a
  number, both read as the room's key.
- **It reads the run's agent and room** from `env` of the `run.json` in the folder the record's `labels.place`
  names, else from the record's variables: the latter too for a person's send, an unreadable file or a blank
  value. Room `0` is no room. `BMO_BRAIN_AGENT` and `BMO_RUN_NAME` come from the record's variables alone.
- **It reads the base beside the agent's brain** for `brain_list` and `brain_similar` (`docs/design.md`, 「The
  layers a reading takes」), unless the record's `BMO_BRAIN_BASE` is `off`, which the session's issuer writes
  where the delegation chain's `brain.global` resolves false for the person the session acts for. The base's
  answer is the same ask of the base, its live `active` rows alone, less the rows whose `sourceBrainId` label
  names the agent's brain, and stands under `base` beside the agent's own; where no base stands it is empty, and
  where the base cannot be read the agent's own answer stands alone. Every write stays the agent's own brain's.
- **It reads the paired agents' brains beside the agent's own** for `brain_list`, `brain_similar` and
  `brain_recall` (`docs/design.md`, 「Shared reading」). On every call it asks agency
  `GET /supervisors/{agent}/memory-shares` under the key above, on this machine's `AGENCY_CONTROL_PORT`, read
  from its own environment, else `env/agency.env` of the data root, else 3220, and reads each agent `reads`
  names: the one brain of the kind `agent` under that name and its `ownerAccount`, over the shared routes, in the
  turn's room. A list and the likes carry those rows under `shared`, each saying whose it is in `from`. A recall
  asks its own brain first, then each partner's under an equal part of a third of the own answer's
  `budgetTokens`, and puts each partner's block under a line naming it at the end of `block`; `chosen` names the
  agent's own rows alone. Only this part drops where the data root names no agency or holds no key, agency does
  not answer within 1 second or answers anything but the pairs, or a partner's brain cannot be read.
- **Its entries,** each one call: `brain_episode` (`POST /brains/{brainId}/memories`, type `episode`),
  `brain_similar` (`POST …/similar`), `brain_learn` (`POST …/learnings`, the call's session key),
  `brain_schedule` (`set` and `remove` by `POST …/versions`, `preview` by `POST /schedule-previews`, the other
  actions by `PATCH …/schedule`),
  `brain_recall` (`POST …/recall`, the room the run's and the session key the call's), `brain_move`
  (`PATCH …/memories/{memoryId}`), `brain_confirm` (`POST …/confirmations`), `brain_fix` (`PUT …/memories/{memoryId}/fixed`), `brain_list`
  (`GET …/memories`, recording no use where `order` is `lastConfirmedAt`, and `GET …/schedules` for the next turns of the promises it lists), `brain_unconsolidated` (`GET …/unconsolidated`), `brain_consolidated`
  (`POST …/consolidated`), `brain_fold` (`POST …/folds`, the session key the call's, refused where the call
  has none), `brain_conflicts` (`GET …/conflicts`), `brain_settled` (`POST …/conflicts/settled`), `brain_duplicates` (`GET …/duplicates`), `brain_merge` (`POST …/merges`) and `brain_apart`
  (`POST …/duplicates/apart`). It writes as
  `agent-session`. `brain_learn` answers `relatedOrders` only where there are any, and `brain_move` takes the
  `reason` a memory is moved for and answers the `text`, `reason` and `pendingBy` of one it holds back.
- **A stored schedule says where it wakes:** `brain_learn` with a `schedule` and `brain_schedule` `set` are
  refused where it names no `room`, the run's room not standing in for it.
- **The recall of each step has a switch:** where the record's `BMO_BRAIN_LOOP_RECALL` is `off`, a
  `brain_recall` with `step` true answers an empty `block` and `chosen` without asking the brain.
- **Its manual, `tools/brain/manual.md`, is how the entries are used:** reading the recall and looking up what
  it does not hold, keeping episodes, judging a candidate against its likes and learning it, promises and their schedules, checks,
  follow-ups and states, nodes and checking what still holds, lessons, names, consolidation, orders that contradict, duplicates and merges, the
  language of a memory, and each refusal with what to do next. Every entry names it, so the tool host's
  describe answers it and the session is handed it with its first call of one; the deployment places it beside
  the manifest.
- **Its marks and its fold are keyed by the call's session key:** the record's `BMO_RUN_NAME`, else
  `BMO_SESSION_KEY` of the tool's own environment, an empty value counting as none. `brain_recall` and
  `brain_learn` mark under it and `brain_fold` clears the marks under it. A call with neither marks nothing.
- **A call waits for the brain's answer** however long it takes: each entry is unbounded to the tool host, so
  no timeout ends it, only the brain's answer, a refused or broken connection, or its caller going away.
- **A deployment places it** in `tools/brain/.placed/` inside the release: the executable, the manifest, the
  schemas and the manual; and once the release stays up, registers that folder with the tool host as the
  service's own tool, so no hand touches the registry. The registration allows every capability the manifest
  asks for, `room.chat` and `brain.lessons`: the host refuses a manifest asking for one it does not allow
  and keeps the tool it already holds.

`GET /discipline` answers `text/plain`: the discipline a chat agent's system prompt carries, how it reads and
writes its brain every turn, the same text the skill ships as `every-turn.md`.

## The memory tool

The tool host serves the memory tool, `tools/memory/`, to a chat agent's session: `tool.toml` declares its
entries in the `bmo` namespace, each for a session holding the `room.tools` capability, and the executable
`memory-tool` answers one call handed on standard input with one tool result on standard output, as the tool
host's call protocol states.

- **It reads and writes an agent's room memories** through the brain's own routes: it finds the brain and the
  agent's brain by the same environment and run variables the brain's own tool reads, and links a write to
  the run's room where the call names none. It presents the bearer the brain's own tool does: the agency unit's
  key where the data root holds one, else the token.
- **It holds no grant.** The session's `room.tools` capability is the whole of what each entry asks.
- **Its entries,** each one call of a route through the brain's client, the row it names by the id or the key
  the call gives and its writes made as `agent-session`: `memory_list` (`GET …/memories`), `memory_add`
  (`POST …/memories`, or `POST …/learnings` with the source `own` where the call names `situations` or
  `matters`), `memory_update` (`POST …/memories/{memoryId}/versions`), `memory_done` and
  `memory_candidate` (`PATCH …/memories/{memoryId}`), `memory_retire`
  (`PATCH …/memories/{memoryId}`), and `memory_revive` (`POST …/memories/{memoryId}/restorations`).
- **Its manual, `tools/memory/manual.md`, is how the entries are used:** how a memory is named, each entry's
  arguments and answer, and each refusal with what to do next. Every entry names it; the deployment places it
  beside the manifest.
- **A deployment places it** in `tools/memory/.placed/` inside the release: the executable, the manifest, the
  schemas and the manual; and once the release stays up, registers that folder with the tool host as the
  service's own tool, so no hand touches the registry.

## The harness plugin

The plugin is `brain-harness`: the MCP server `bmo-brain mcp` starts on standard input and output, and the
skill `skills/brain-harness/SKILL.md`, which tells a harness how to use it. The server reaches the
service at `--brain <url>` (or `BRAIN_URL`) with the token `--token` (or `BRAIN_TOKEN`). Each tool is one
call of one route through the brain's client, `bmo-brain-client`, a tool of a brain's route taking `brainId`
(and `memoryId`) beside the route's own fields; a failure comes back as a tool error carrying the route's
status, code and sentence. A harness finds or makes its brain with `brain_brains` and `brain_brain_add`,
reads what a turn should know with `brain_recall`, writes what it learns with `brain_memory_write` and
`brain_memory_version`. The server sends no notifications.

| Tool | Route |
|---|---|
| `brain_brains` | `GET /brains` |
| `brain_brain_add` | `POST /brains` |
| `brain_subjects` | `GET /brains/{brainId}/subjects` |
| `brain_subject_add` | `POST /brains/{brainId}/subjects` |
| `brain_layers` | `GET /brains/{brainId}/layers` |
| `brain_layer_add` | `POST /brains/{brainId}/layers` |
| `brain_memories_list` | `GET /brains/{brainId}/memories` |
| `brain_memory_write` | `POST /brains/{brainId}/memories` |
| `brain_memory_read` | `GET /brains/{brainId}/memories/{memoryId}` |
| `brain_node_add` | `POST /brains/{brainId}/nodes` |
| `brain_node_phrasing_add` | `POST /brains/{brainId}/nodes/{nodeId}/phrasings` |
| `brain_node_link` | `POST /brains/{brainId}/memories/{memoryId}/nodes` |
| `brain_node_unlink` | `DELETE /brains/{brainId}/memories/{memoryId}/nodes/{nodeId}` |
| `brain_memory_merge` | `POST /brains/{brainId}/merges` |
| `brain_memory_version` | `POST /brains/{brainId}/memories/{memoryId}/versions` |
| `brain_memory_move` | `PATCH /brains/{brainId}/memories/{memoryId}` |
| `brain_memory_fix` | `PUT /brains/{brainId}/memories/{memoryId}/fixed` |
| `brain_hits` | `POST /brains/{brainId}/hits` |
| `brain_confirmations` | `POST /brains/{brainId}/confirmations` |
| `brain_types` | `GET /brains/{brainId}/types` |
| `brain_recall` | `POST /brains/{brainId}/recall` |
| `brain_fold` | `POST /brains/{brainId}/folds` |
| `brain_learn` | `POST /brains/{brainId}/learnings` |
| `brain_similar` | `POST /brains/{brainId}/similar` |
| `brain_unconsolidated` | `GET /brains/{brainId}/unconsolidated` |
| `brain_consolidated` | `POST /brains/{brainId}/consolidated` |
| `brain_conflicts` | `GET /brains/{brainId}/conflicts` |
| `brain_conflicts_settled` | `POST /brains/{brainId}/conflicts/settled` |
| `brain_duplicates` | `GET /brains/{brainId}/duplicates` |
| `brain_apart` | `POST /brains/{brainId}/duplicates/apart` |
| `brain_persona` | `GET /brains/{brainId}/persona` |
| `brain_sheet` | `GET /brains/{brainId}/subjects/{subjectId}/sheet` |

## The client

The service publishes its client in two languages, both from `docs/openapi.json`:

- **Rust:** `bmo-brain-client`, under `crates/client`, carries every body and member above as a Rust type
  and one method for each route. The document is generated from those types, so the crate and the
  document cannot differ.
- **TypeScript:** the package `bmo-brain-client`, under `package/`, carries the document's bodies as the
  types `openapi-typescript` generates and a typed call for each route over `openapi-fetch`. Every call
  carries the bearer token, and the call asks for JSON, so `GET /events` answers a page; a caller that
  reads the live stream reads server-sent events from the same route itself. `bun run generate` writes the
  types from the document, and the package's check fails where they differ.

A downstream checkout installs the TypeScript package from its pack: `bun pm pack` in `package/` makes
`bmo-brain-client-<version>.tgz`, which the checkout adds by path. The package and the document both carry
the placeholder version the service's manifest names, and the package's tests fail where its types or its
version differ from the document. The running service's version is its health's and its MCP server's.

## Codes

Every failure is the common error shape, `code` and `error`.

| Status | `code` | When |
|---|---|---|
| 400 | `bad-request` | the body, the query or a key is not the shape the route takes; the sentence names what is wrong |
| 401 | `unauthorized` | the token is missing or wrong, or the service's token on the console bundle's routes |
| 403 | `forbidden` | a key that holds nothing on the route's kind, or declares another unit's set; the approval of an order held back, by any caller but the console; the console's token on a route the screen does not use, or without the role the screen needs; a write of a member's standing that an org brain takes from a head alone |
| 404 | `no-route` | no route answers this method and path |
| 404 | `not-found` | nothing stands at the key the path names |
| 400 | `holidays-unknown` | a schedule reads the public holidays of a country that nothing computes or tables |
| 409 | `similar-node` | a learning would make a node near one that stands; `nodes` names those |
| 409 | `conflict` | the member's state does not allow the change, which includes every write that would change or close a memory a holder left standing; the sentence names that holder, and only the holder's next declaration or a withdrawal of its key ends the member |
| 410 | `gone` | an event stream resumed from before the oldest event kept |
| 500 | `failed` | the service failed; the sentence is the failure |
