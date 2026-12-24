-- The promises of memories (docs/design.md, 「Schedules」): the schedule a version of a memory carries, and what
-- the brain keeps of running it. No row that stands changes.

ALTER TABLE public.memories ADD COLUMN schedule jsonb;

-- How one lineage's schedule runs. `seed` is the lineage it began under, which a merge keeps. `schedule` and
-- `rules` are what the state was reckoned from, `settled_at` the moment the rules were set. Turns up to `cursor`
-- are behind it, as of the moment `read_at`. `told` and `done` are kept by the rule's place, `open` is the turn rung and not yet done, and
-- `again_at` is when it is told again.
CREATE TABLE public.schedules (
    lineage_id bigint PRIMARY KEY REFERENCES public.memories(id) ON DELETE CASCADE,
    brain_id bigint NOT NULL REFERENCES public.brains(id) ON DELETE CASCADE,
    seed bigint NOT NULL,
    schedule jsonb NOT NULL,
    rules jsonb NOT NULL,
    settled_at bigint NOT NULL,
    cursor bigint NOT NULL,
    read_at bigint NOT NULL,
    told jsonb DEFAULT '{}' NOT NULL,
    done jsonb DEFAULT '{}' NOT NULL,
    open jsonb,
    next_turn text,
    next_at bigint,
    again_at bigint,
    standing text NOT NULL CHECK (standing IN ('due', 'waiting', 'paused', 'ended', 'unfound', 'stopped'))
);
CREATE INDEX schedules_by_next ON public.schedules USING btree (next_at) WHERE (next_at IS NOT NULL);
CREATE INDEX schedules_by_again ON public.schedules USING btree (again_at) WHERE (again_at IS NOT NULL);
CREATE INDEX schedules_by_brain ON public.schedules USING btree (brain_id, next_at, lineage_id);

-- One telling of one turn: the first is `nth` 0, each repeat the next. `missed` counts the turns passed over
-- with it, `failure` is why the last attempt to deliver it failed.
CREATE TABLE public.schedule_tellings (
    lineage_id bigint NOT NULL REFERENCES public.memories(id) ON DELETE CASCADE,
    turn text NOT NULL,
    nth integer NOT NULL,
    at bigint NOT NULL,
    state text NOT NULL CHECK (state IN ('owed', 'told', 'dropped')),
    missed integer DEFAULT 0 NOT NULL,
    unconfirmed boolean DEFAULT false NOT NULL,
    attempts integer DEFAULT 0 NOT NULL,
    retry_at bigint DEFAULT 0 NOT NULL,
    failure text,
    told_at bigint,
    PRIMARY KEY (lineage_id, turn, nth)
);
CREATE INDEX schedule_tellings_owed ON public.schedule_tellings USING btree (retry_at) WHERE (state = 'owed');

-- What another unit said happened.
CREATE TABLE public.schedule_signals (
    id text PRIMARY KEY,
    event text NOT NULL,
    subjects jsonb DEFAULT '[]' NOT NULL,
    at bigint NOT NULL,
    heard_at bigint NOT NULL,
    agent_key text
);
CREATE INDEX schedule_signals_by_event ON public.schedule_signals USING btree (event, at);

-- A time another unit keeps, which a promise may stand before or after.
CREATE TABLE public.schedule_anchors (
    unit text NOT NULL,
    key text NOT NULL,
    schedule jsonb NOT NULL,
    lasts jsonb,
    updated_at bigint NOT NULL,
    PRIMARY KEY (unit, key)
);

-- One year of a country's public holidays as somebody tabled them.
CREATE TABLE public.holiday_years (
    country text NOT NULL,
    year integer NOT NULL,
    days jsonb NOT NULL,
    updated_at bigint NOT NULL,
    PRIMARY KEY (country, year)
);
