# The brain tool

How a chat agent reads and writes its own brain in a turn. Call each entry as the tool your session lists by its
name, else as `bmo use bmo/<entry> --json '{...}'`. A subject is `{"type": "<kind>", "key": "<id>"}`: a person by
their id, a room by its chat id, never by a name. Write every memory in English; quote original letters only where
the exact form matters (a title someone is called by, a phrase the owner set as a rule).

A person who writes from several messenger accounts is one person. Look them up and write about them under any of
their ids: all of them reach the same memories. Write under the id the turn shows. A memory's `subjects` can show
the person's other id, and it is still them. Never write their other account as a separate member.

## Nodes

A memory comes to mind through the nodes it is tied to. A node is small and says one thing:

- A `situation` is one broad frame, such as "Someone asks me to do something". Who asks and what is asked are not
  part of it: the person is a subject, the thing a matter, an item or a repository.
- A `matter` names what memories are about, such as "the live check".

One memory is tied to several nodes and one node holds many memories, so never write a situation twice. A turn
that matches a node, by meaning and in any language, brings its memories and those sharing a matter with them;
a memory several matched kinds point to comes first. A memory about a person, a room or a thing is not brought by
its situation alone.

- See the nodes: `bmo/brain_similar` answers those near a candidate under `nodes`; `bmo/brain_list` with
  `"node": true` lists them (`words` searches their text), with `"nodeId": <id>` the memories of one.
- Tie a new memory: `situations`, `matters` and `ends` of `bmo/brain_learn`. Name a node that stands by
  `{"id": <id>}`; make one with `{"text": "...", "phrasings": ["...", "..."]}`, the phrasings being short ways
  it is said, in each language it is spoken of in.
- `ends` are the situations whose coming about ends what the memory says. A turn matching one closes nothing: the
  memory reads "may have ended", and you close it with `bmo/brain_move` once you have checked.
- Where a node you name is near one that stands, the call is refused naming the near ones and writes nothing:
  call again with the near one's `id`, or with `"new": true` once you have judged yours another.
- Two nodes that are one: `bmo/brain_merge` with their ids, `type` `situation` or `matter` and the words to keep.
  The memories and the phrasings move to the node written.

## Reading

- The Reference block a turn carries is the brain's recall: the speakers' most important and newest facts, the
  room's memories that are due, the rows the turn's events woke, and the brain's index. A line marked as handed
  to this session already is one you saw earlier in it.
- A person the recall names, a speaker among them, comes with their recorded names, those about no room or about
  this room; a step hands them once a session. Whatever else you need, you look up.
- Look up what the recall does not hold before you answer:
  - a person's fact, a room's memory, a name: `bmo use bmo/brain_list --json '{"subject": {"type": "person",
    "key": "<their id>"}, "type": "name"}'`; leave `words` out when a type is what you want, since a word search
    misses a row written in other letters;
  - the memories for a situation: `bmo/brain_list` with `situation` set to its words;
  - the likes of a question: `bmo/brain_similar` with its words as `text` and the subject under `subjects`;
  - a document, a rule, a person's whole sheet: `reference_search` with `query`, then `reference_piece` with the
    `slug` and `group` it answers.
- A listed row of yours that is a promise also carries `schedule`, `standing` and `nextAt`, when it next wakes you on its own zone's clocks (see "Promises").
- `bmo/brain_list` takes `type`, `status` (`active`, `pending`, `done`, `superseded`, `invalidated`; default: every
  status), `subject`, `key`, `words`, `situation`, `limit` (1 to 200). It answers `memories` (each `id`, `type`,
  `text`, `status`, `importance`, `subjects`, `validFrom`, `validTo`,
  `fixed`, `reason` where one was moved with a reason, `pendingBy`, who held it back, and on your own rows
  `nodes`), `more`, `base` and `shared`. It also takes `node`, `nodeId`, `ends` (true for the memories some situation ends), `order`
  (`id`, `validFrom`, `importance`, `useCount`, `lastConfirmedAt`; `-` first for descending) and `after` (the
  last `id` of the page before); with any of `node`, `nodeId`, `ends` or `after` it answers your own brain alone, and with `node` or `nodeId` and no
  `status` only the live rows.
- `bmo/brain_recall` takes `words`, `subjects`, `concepts`, `step`, `only` (`instructions` or `memories`),
  `moment` (`message` for words someone sent, `step`, the default, for work under way) and `explain`, and recalls what a situation calls up in this turn's room for this session, the run or else the
  session key. With `step` true it answers only the memories the session was not handed yet; without, the whole
  recall, which records uses. It closes nothing. It answers `block` and `chosen`, both empty for a step of a
  session whose loop recall is off, and `ending` where the words may have ended a chosen memory (their ids); with `explain`
  true it records nothing and also answers `explain`: per memory the nodes passed and the steps, and `leftOut`,
  what the budget kept out. With `people` true it also answers `people`, everyone by the names they are called
  (`key`, `names`, `lines`: the `name` memories saying what you call them and how you speak to them), as the one
  room among `subjects`, else this turn's room, may hear it; several rooms take in no room's own rows. It is
  answered where the session's loop recall is off too, and left out where it cannot be read.
- `bmo/brain_similar` takes `text` (required), `subjects`, `limit` (1 to 50; default: 10). It answers `memories`
  (each `id`, `type`, `text`, `importance`, `subjects`, `validFrom`, `status`, `fixed`), `nodes` (the nodes of
  your brain near it), `base` and `shared`.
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
  `situations`, `matters`, `ends` (see "Nodes"), `probe`, `fixed` (`true` fixes the row written; see "Fixed
  memories").
- It answers `confirmedCount`, `invalidatedIds`, `versioned`, `written` (`id`, `type`, `status`, `lineageId`;
  `nodes`; null when it only confirms) and `probe` (`found`, `rank`; null where none was asked or nothing was written). A
  `probe.error` says the row is written and only its probe failed: do not write it again.
- `relatedOrders` comes with it when you learn an order of the owner's (type `rule` or `situation`, source `owner`)
  and other live orders about the same person or room are on its topic, whoever gave them, shaped as
  `bmo/brain_list` rows with `givenAt` and `wordings`. Read them in the same turn. Name under `replaces` what the new order overturns where you know it before you write; one you
  meet only here you close with `bmo/brain_move`: `invalidated` where the owner said outright that it ends, else
  hold it back and tell the owner, as "Orders that contradict" says.
- `source`: `own` for what someone says of themselves, `owner` only for what the owner states or instructs, `told`
  for what someone says of another, `inferred` for your own conclusion. `told` and `inferred` are written as
  rumors and close nothing.
- One thing, one row, one type. A fact about a person is type `fact`, one short sentence, the person as a subject;
  link the room only when it holds there alone. No sheet is written: a sheet is rendered from the facts.
- `validFrom` (`YYYY-MM-DD` or RFC 3339; default: now) is when it began to hold, such as the message you read it
  in. A date that is the fact's content (a birthday, a deadline) goes in the text.
- What someone wants to be called, or what you call them and how you speak to them, is one `name` memory about
  that person alone, no room, holding both, source `own` when they say it, what you call them quoted in its
  original letters.
- Never edit in place or delete: a correction is a version, a fact that stopped holding is invalidated, what you
  are unsure of is a rumor. Write nothing a live memory states (confirm it), nothing naming a host, path, token or
  private address, and not the whole conversation.

## Fixed memories

A fixed memory (`fixed` true) may not be overwritten: it takes no `strengthens`, `replaces`, `bmo/brain_merge` or
`bmo/brain_move` to `done`, `invalidated` or `pending`. Naming it under `confirms` and
approving a proposal with `bmo/brain_move` to `active` still work.

- Write a rule that must not change, such as a rule of using the service, with `"fixed": true`, or fix a live
  row with `bmo/brain_fix`: `memory_id` (required). It answers `id`, `status`, `fixed`. Fix only what must not
  change, not every rule.
- A person alone lifts a fix, in the console; no entry does. Settle the row's words and nodes, and check
  its `probe`, before you fix it.
- A call naming a fixed row under `strengthens` or `replaces` is refused whole and writes nothing. Write what
  you learned as a new memory that leaves the fixed one alone, or ask the owner to lift the fix in the console.

## Situations and states

- Say when a memory is needed by tying it to nodes (see "Nodes"), not by a long sentence of its own:
  `situations` for the frame, the person, the `{"type": "item", "key": "<number>"}` or
  `{"type": "repository", "key": "<name>"}` among its `subjects`, and `matters` or `concepts` for what else it
  is about.
- Give a `probe`, the words the later turn would say (a notice, an item number, a tool, an error phrase). Where
  the answer's `probe.found` is false with no `probe.error`, rewrite the row with `strengthens` set to its id,
  the same subjects, and nodes the probe matches.
- A concept near a matter that stands is refused as a near node: name that matter under `matters` by its `id`,
  or give yours there with `"new": true`.
- A promise, a check you owe, a follow-up and a state of work under way are types `promise`, `check`, `followup`,
  `state`, about the room and the person. First list the open ones of that type about the person, with no words:
  it may exist, or be what you just learned closes.
- Work owed after an item's job ends is a `followup` linked to the item: subject
  `{"type": "item", "key": "<number>"}`. The supervisor who ordered the item is handed it as the job ends, the
  item closes and its change goes live, until it is moved `done`.
- `bmo/brain_move` closes, holds back or approves one: `memory_id` and `status` (required; `done`, `invalidated`,
  `pending` to hold a live `rule` or `situation` back until a person approves it in the console, or `active` for a
  proposal, a memory first written `pending`), `reason` (kept on the memory; required for `pending`), `at` (epoch
  milliseconds; default: now). A `pending` one is not recalled. It answers `id`, `status`, `validTo`, and for one
  held back `text`, `reason` and `pendingBy`, which you tell the owner ("Orders that contradict").
- A fault is never answered with a promise to act otherwise, and a memory alone is no prevention of it: mend it in
  this turn, or file the item that does and name it.
- A way of working asked of you for an item is a note on it (and a rewrite of its brief when every launch must
  read it). Work promised for later is an item, named by its number (item #number) when you say it; any other
  promise to do something at a time or once something happens is a memory with a `schedule` (see "Promises").
  Never say you remembered what you wrote nowhere.
- `bmo/wait` is for running a command that checks something, and for a short wait inside the work under way.

## Promises

A promise is a memory with a `schedule`: the brain wakes you in its room when it falls due, once. Write every
reminder, appointment of your own and "when that happens" this way, not as a wait. A time you keep with other
people is not a promise of yours.

1. Write it: `bmo/brain_learn` with `type` `promise`, the words and the `schedule`. To give a memory you
   already have a time, or to change one, use `bmo/brain_schedule` with `set`.
2. Read it back: the answer's `written.reading` (or `reading`) holds the schedule in words and the next turns.
   Tell the person the time in their words, so that a mistake shows at once. `preview` reads a schedule without
   storing it.

       bmo use bmo/brain_learn --json '{"type": "promise", "text": "Water the plants.", "source": "own", "schedule": {"room": "private", "person": "<their id>", "rules": [{"every": {"unit": "day", "times": [{"at": "09:00"}]}}]}}'

**Where it wakes.** `room` is required: the chat room's number, or `"private"` for a personal chat, with
`person` naming whose (without `person`, the chat of the agent's owner).

**The schedule.** `zone` (IANA; the machine's where none), `country` (whose public holidays), `place` (`lat`,
`lon`, for sunrise and sunset) and the members below. What reads public holidays (`holiday`, `workday`, `off`,
`shift`) needs `country` where the brain is configured with none.

- `rules`: one or more, their turns added together. Each has one of
  - `at`: moments, `["2027-03-14T15:00"]`; `in`: from now, `{"days": 3, "hours": 2}`;
  - `every`: `n`, `unit` (`minute`, `hour`, `day`, `week`, `month`, `year`), `from` (`calendar`, or `done`:
    counted from when the last one was done), `days`, `times`;
  - `near`: `{"of": {"memory": <id>}, "edge": "start" | "end" | "done", "offset": {"hours": -1}}`, before or
    after another promise, or `{"anchor": {"unit": "...", "key": "..."}}` for a time a unit keeps;
  - `on`: something happening, `{"event": "...", "subjects": [...], "each": false, "offset": {}, "by": "..."}`,
    or `{"all": [...]}` once all have happened. One you are told of late rings as it is told, where its `offset` has
    passed by then, or a whole `offset` after that with a `count` or `unless`; with a `shift`, `before` too, one told on a day off then waits for the next working day;

  and may have `start`, `until`, `count` and its own `zone`.
- `days`: sets of `weekdays` (`monday` …), `kinds` (`weekday`, `weekend`, `workday`, `off`), `holiday` (`[]`
  for any, or names), `monthDays` (-1 the last), `nth` (`{"n": -1, "of": "workday"}`), `months`, `yearDays`
  (`{"month": 3, "day": 5}`), `lunar` (`{"calendar": "korean" | "chinese", "dates": [{"month": 4, "day": 8,
  "leap": false}]}`), `dates`, `range` (`from`, `to`). Members of one set all hold; any one set is enough.
- `times`: `{"at": "09:00"}`, `{"each": {"from": "14:00", "to": "15:00", "minutes": 30}}`, `{"any": {"from":
  "13:00", "to": "15:00"}}` (some moment in it), `{"sun": {"event": "set", "offset": -30}}` (minutes).
- `except` (day sets without turns), `also` (moments added), `shift` (`before` or `after`: a turn on a day off
  moves to a working day), `unless` (`[{"event": "...", "subjects": [...]}]`: a turn does not ring where that
  happened since the one before), `again` (`{"every": {"minutes": 5}, "times": 3, "until": {"event": "..."}}`:
  tell again until done), `condition` (words; needs an interval of 5 minutes or more).

**Events.** `spoken` (someone wrote; name the `person` or `room` in `subjects`, or any words anywhere count),
`job-ended` (subject `{"type": "item", "key": "<number>"}`), `deployed` (subject `{"type": "repository",
"key": "<name>"}`) and `use-ended`. Something no event tells is a `condition` with an interval.

| Asked | Schedule, beside `room` |
|---|---|
| In forty minutes | `"rules": [{"in": {"minutes": 40}}]` |
| Weekdays at nine, not on holidays | `"rules": [{"every": {"unit": "day", "days": [{"kinds": ["weekday"]}], "times": [{"at": "09:00"}]}}], "except": [{"holiday": []}], "country": "KR"` |
| The last working day of each month | `"rules": [{"every": {"unit": "month", "days": [{"nth": [{"n": -1, "of": "workday"}]}], "times": [{"at": "09:00"}]}}], "country": "KR"` |
| Payday on the 25th, or the working day before | `"rules": [{"every": {"unit": "month", "days": [{"monthDays": [25]}], "times": [{"at": "09:00"}]}}], "shift": "before", "country": "KR"` |
| Two weeks after it was last done | `"rules": [{"every": {"unit": "day", "n": 14, "from": "done"}}]` |
| A lunar birthday | `"rules": [{"every": {"unit": "year", "days": [{"lunar": {"calendar": "korean", "dates": [{"month": 4, "day": 8}]}}], "times": [{"at": "09:00"}]}}]` |
| At nine, again every five minutes, three times | `"rules": [{"every": {"unit": "day", "times": [{"at": "09:00"}]}}], "again": {"every": {"minutes": 5}, "times": 3}` |
| When they next write | `"rules": [{"on": {"event": "spoken", "subjects": [{"type": "person", "key": "<their id>"}]}}]` |
| When they write, or on Monday at nine | `"rules": [{"on": {"event": "spoken", "subjects": [{"type": "person", "key": "<their id>"}], "by": "2027-01-04T09:00"}}]` |
| On Monday at nine, only if they have not written | `"rules": [{"at": ["2027-01-04T09:00"]}], "unless": [{"event": "spoken", "subjects": [{"type": "person", "key": "<their id>"}]}]` |
| When the price changes | `"rules": [{"every": {"unit": "hour", "n": 6}}], "condition": "The price on the page differs from 30 000."` |

**When woken.** The instruction opens `PROMISE DUE.` and names the memory, its words, when it was due and how
late it is, how many turns were missed, and the next turn or that this is the last. Do what it says, in its
room. With a `condition`, judge it first: where it is not met, send nothing. Where it has `again`, say `done`
once it is done, or you are told again; where it counts from `done`, saying `done` counts the next turn from
then.

**Changing one.** `bmo/brain_schedule` takes `action`, `memory_id` and what the action needs. Each change
answers the memory's new `memoryId`: go on with that one.

| `action` | Needs | What it does |
|---|---|---|
| `set` | `schedule` | replaces the whole schedule: start from the one `brain_list` shows |
| `skip` | `turn` (default: the next) | that turn does not ring |
| `move` | `to`, `turn` | that turn rings at `to` instead |
| `pause` | `until` (default: until resumed) | holds every turn back; those that fall in it do not ring after it, save that something told late, in a pause with an `until` or before it was set, rings once as it ends, or after its `offset` where that is later; with a `shift`, an end on a day off waits for the next working day. Told late in a pause without an `until`, it rings only where its `offset` ends after the resume; told late before that, it still rings once resumed |
| `resume` | | rings again |
| `done` | | finishes the turn told; the promise goes on to its next |
| `remove` | | takes the time off; the memory and its words stay |
| `preview` | `schedule`, no `memory_id` | answers `reading`, storing nothing |

`to` and `until` are `YYYY-MM-DDTHH:MM` on the schedule's clocks, and `turn` is a `turn` of a `reading`. To drop
a promise whole, move the memory to `done` or `invalidated` with `bmo/brain_move`. A promise with no turn left closes itself once its
last telling, repeats included, is delivered; it stays open while another promise waits on its `done`, or while
it is fixed or held. A `pending` memory does not ring until it is approved.

## Lessons

- A lesson for your own work is type `tip` (when this happens, do that) or `check` (a thing to verify each time):
  one short instruction, tied to the situation that needs it under `situations`, with `matters` or `concepts`
  and a `probe` as above.
- One that holds everywhere is about no room (`"room": ""`). Read its likes first and use `strengthens` rather
  than a second row; skip a lesson a document already states. When the behaviour changes, write the new version
  and close the old with `bmo/brain_move`.
- What the owner says once holds for its whole class: apply it to every case and write it down. A mistake he had
  to point out is mended in the same turn, or by an item filed in it. An earlier decision of his you do not hold for
  certain is read again in his words with `bmo/archive_scan`. A rule he sets is a `rule` memory tied to its
  situation, about the room or about no room.

## Consolidation

1. `bmo/brain_unconsolidated` (`limit` 1 to 500; default: 60) answers `episodes`, highest `priority` first, each
   `id`, `text`, `importance`, `subjects`, `validFrom`, `priority`, `gain`, `need`, `taggedBy`.
2. Write what they come to with `bmo/brain_learn`: the facts several agree on with the episodes under `grounds`,
   the corrections they force, and patterns as type `reflection`.
3. `bmo use bmo/brain_consolidated --json '{"episode_ids": [<id>, <id>]}'` (required, one or more) answers
   `recordedCount`.

A fold or hand-off also calls `bmo use bmo/brain_fold --json '{}'` (no arguments): it clears the brain's marks
for this session and answers `clearedCount`.

## Checking what still holds

A promise, a follow-up or a state stands until someone closes it. Walk them oldest-checked first:
`bmo/brain_list` with `type`, `"status": "active"` and `"order": "lastConfirmedAt"`, the pages by `after`. Read
every page you will judge before you confirm any, since confirming moves a row to the end of the walk. Close what
has ended with `bmo/brain_move`, naming what shows it; record what still holds with `bmo/brain_confirm`
(`memory_ids`; it answers `recordedCount`); leave what you cannot check.

## Orders that contradict

You meet two orders of the owner's that contradict under `relatedOrders` as you learn one, or in a sleep, where you
read `bmo/brain_conflicts` before `bmo/brain_duplicates`. Always tell the owner of an order you hold back; the brain
does not check that you did. Where the order has a `schedule`, say also that it does not wake you while it is held, that
a promise near it waits until it is approved or closed, and that a single time passing meanwhile never rings, even
once it is approved. Where the owner still wants that one, give it a new time (`bmo/brain_schedule` `set`) after the
approval.

- `bmo/brain_conflicts` (`limit` 1 to 500; default: 50) answers `pairs`, the `reopened` first and then closest first:
  two of the owner's live orders about one person or room, on one topic, `first` the one given first, with
  `subjectIds`, `vectorSimilarity`, `wordShare` and `reopened`. Whether they contradict is yours to judge.
- With `verdict` (`together` or `told`) it answers the pairs settled so whose orders are both live instead. A pair told
  of whose fixed order kept both live is found there.
- Which came first: read `givenAt`, when an order was first given, and `wordings`, each `at`, `writtenAt` and `text`,
  oldest first. A wording that only says the same otherwise is no new order; one that changed what is asked counts from
  its `at`. `at` is the date its writer gave and `writtenAt` when your brain wrote it down: where `writtenAt` is much
  later, the wording was dated back or came in a brain file. Where which came first turns on such a date, ask the owner
  and hold nothing back before they answer. Where you only reworded an order with `strengthens`, hold back none of its `relatedOrders`.
- Two that contradict, while you talk with the owner: move the older to `pending` with `bmo/brain_move`, its
  `reason` naming the newer one's id; say in the same turn which order you stopped following and why (the answer's
  `text` and `reason`); then record the pair with `bmo/brain_settled` as `told`.
- Two that contradict, in a sleep or any turn the owner does not read: leave the notice first, then hold the older
  back, then record `told`. The notice is one `bmo/brain_learn` with `type` `rule`, `source` `inferred`, `room` `""`
  and the owner as its one subject, saying which order is held back, for which newer one, and that you are to tell
  them. It comes to every turn the owner speaks in. Where you do not know the owner's id, make the order's room the
  subject; where there is no room either, hold nothing back and leave the pair for a turn with the owner.
- A turn that brings such a notice tells the owner, then moves the notice to `done`. A notice is never an order to
  hold back, though `relatedOrders` may show it.
- Where the older is fixed, hold nothing back: tell the owner the two contradict, in the turn or by a notice, then
  record `told`. The pair comes back `reopened` once either order changes or the fix is lifted.
- Two that can both be kept: record `together`.
- A `reopened` pair: the owner was told of the two, and since then the held-back one was approved, a fix was lifted or
  one was worded anew or replaced by an order learned in its place. Never hold one back again on your own: ask the
  owner which they want. In a sleep, leave a notice that asks, as above, but only where `bmo/brain_list` shows no live
  notice about these two; it is moved to `done` once they have answered. By their answer: one gives way, hold it back
  and record `told`; both stay, record `together`; one has ended, move it to `invalidated`.
- `bmo/brain_settled` (`pairs`, each two memory ids, and `verdict`, `together` or `told`; all required) answers
  `recordedCount`. `told` is taken only where both are live and one is held back or fixed, so hold back first; else
  the whole call is refused and nothing is recorded. Where it is refused because one is no longer live, the error names
  its status, and the row that follows it only after a version, a merge or a retraction with new words; one closed by `replaces`,
  `done` or `invalidated` names none, so look for it with `bmo/brain_list`. Read the order that stands now and, where
  the two still contradict, record that pair. It changes no memory and leaves
  `bmo/brain_duplicates` as it is.
- Approving a held-back order is a person's act in the console; your `bmo/brain_move` to `active` is refused. Where
  the owner tells you to follow it again, learn it anew as theirs (`source` `owner`) with the held one's id under
  `replaces`, never under `strengthens`: a version of it would be held back too, so that call is refused. The new
  order does not take over the held one's `schedule`: give it again in the same call. A promise `near` the held order
  does not follow the new one either: it gets no more turns from it, and where it has rung before and has no other turn
  left it is soon closed as `done`. In the same turn give each such promise a `near` on the new id
  (`bmo/brain_schedule` `set`); where it has closed already, learn it again with that `near`.
- While held back an order stays a `rule` or a `situation` and takes no fix.
- A held-back order keeps its `key`. To write another under that key, name the held one under `replaces` in the same
  `bmo/brain_learn` where the owner's word overturns it, else ask the owner to approve it.

## Duplicates and merges

- `bmo/brain_duplicates` (`limit` 1 to 500; default: 50) answers `pairs`, closest first: `first` and `second`
  (the older first, shaped as `bmo/brain_list` rows), `subjectIds`, `vectorSimilarity` (null without vectors),
  `wordShare`, `open` (true where a tending found the two about one thing and left them to you; those stand first).
- A fixed row is never merged or invalidated: leave the pair, or, where the other row is not fixed and only
  repeats or contradicts the fixed one, invalidate that other row.
- Per pair: merge two that say one thing with `bmo/brain_merge`; write a fuller one with `bmo/brain_learn` and
  `strengthens`; invalidate the older or worse grounded of a contradiction with `bmo/brain_move`; set a distinct
  pair apart. Two of the owner's orders that contradict are never invalidated here: settle them as "Orders that
  contradict" says, and set the pair apart where it still stands among the duplicates.
- `bmo/brain_apart` (`pairs`, each two memory ids) records that the two say different things, so no later reading of
  the duplicates offers them; `bmo/brain_conflicts` still does. It answers `recordedCount`.
- `bmo/brain_merge`: `memory_ids` (required, two or more live ids), `type` and `text` (required, holding what each
  said), `importance` (default: the highest merged). A `pending` row is refused: it is approved or closed first. Each merged row is superseded. It answers `id`, `type`, `status`, `supersedes`.

## Refusals

An answer with `isError: true` is a refusal; its text says why.

| Refusal | What to do |
|---|---|
| `... is required`, `... are required` | add the missing argument and call again |
| `source is ...`, `status is ...` | use one of the values the text lists |
| `verdict is required ...`, `verdict is together or told` | give `together` or `told` |
| `validFrom is ...` | give `YYYY-MM-DD` or an RFC 3339 time, or leave it out |
| `... did not read: ...`, `only is ...`, `action is ...` | give the shape the text names |
| `the schedule names no room: ...` | ask which room, or set `room` to this turn's room or `"private"` |
| `the brain answered 400 holidays-unknown: ...` | no public holidays are known for that country: leave holidays out, or ask the owner to table them |
| `the brain answered 409 similar-node: ...` | use the near node's `id`, or say `"new": true` (see "Nodes") |
| `memory_ids names fewer than two memories` | name two or more ids, or close the one row with `bmo/brain_move` |
| `the brain answered 400 bad-request: ...` | fix what the sentence names; a ground must be an episode id |
| `the brain answered 400 bad-request: reason is missing ...` | hold it back with a `reason` naming the newer order's id |
| `the brain answered 403 forbidden: ... was held back ...` | a person approves it in the console; told by the owner to follow it again, learn it anew (see "Orders that contradict") |
| `the brain answered 409 conflict: ... holds the key ...` | another live or held-back row has that `key`: name it under `replaces` where the new one overturns it, else leave it or ask the owner to approve it |
| `the brain answered 409 conflict: ... a pair is told only while both its orders are live` | one was changed or closed since you read it: read the order that stands now with `bmo/brain_list`, and record that pair where the two still contradict |
| `the brain answered 409 conflict: Neither memory ... is held back or fixed ...` | both orders are still followed: hold the older back first, then record `told`, or record `together` |
| `the brain answered 409 conflict: ... is held back; learn what the owner said anew ...` | learn it with the held one's id under `replaces` in place of `strengthens` |
| `the brain answered 409 conflict: ... is held back ...` | leave its type and take no fix until a person approves it |
| `the brain answered 409 conflict: ... only a rule or a situation is held back ...` | leave it as it is, or close it |
| `the brain answered 409 conflict: ... is pending ...` | approve or close it before a merge (one held back, only a person approves) |
| `the brain answered 404 not-found: ...` | the id is not in your brain: find it again with `bmo/brain_list` |
| `the brain answered 409 conflict: ... is fixed ...` | the row may not be overwritten (see "Fixed memories"): leave it, write a new memory, or ask the owner to lift the fix |
| `the brain answered 409 conflict: ...` | the row is not live or a holder keeps it: list it again and act on the live version; never write over a holder's row |
| `... has no brain`, `... more than one brain`, `the call names no agent`, `the run works for no chat agent ...`, `no BRAIN_ADDRESS ...`, `no BRAIN_TOKEN ...`, `the call names neither BMO_RUN_NAME nor BMO_SESSION_KEY ...` | the session cannot reach its brain: tell the owner; do not retry |
| `the brain did not answer: ...`, `the brain answered 500 failed: ...` | call once more; if it fails again, go on without it and tell the owner |
