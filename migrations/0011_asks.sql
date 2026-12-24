-- What recall keeps of the asks it reads again, and what the nightly tending of a brain keeps
-- (docs/design.md, 「Recall」 and 「Sleep」). No row that stands changes.

-- One ask read after its answer. `vectors` holds the vectors of the words' pieces one after another, each of
-- `model`'s length. `needed`, `passed`, `handed` and `waiting` name memories by their lineage. `waiting` is what
-- the session's next ask is handed: null until the reading ends, empty once handed or folded. `complete` says
-- every question of the reading answered.
CREATE TABLE public.asks (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    brain_id bigint NOT NULL REFERENCES public.brains(id) ON DELETE CASCADE,
    at bigint NOT NULL,
    words text NOT NULL,
    moment text DEFAULT 'step' NOT NULL,
    subject_ids bigint[] NOT NULL,
    only_part text,
    session_key text NOT NULL,
    model text,
    vectors real[],
    needed bigint[] DEFAULT '{}' NOT NULL,
    passed bigint[] DEFAULT '{}' NOT NULL,
    handed bigint[] NOT NULL,
    waiting bigint[],
    complete boolean DEFAULT false NOT NULL,
    checked_at bigint
);
CREATE INDEX asks_by_session ON public.asks USING btree (brain_id, session_key);
CREATE INDEX asks_by_time ON public.asks USING btree (brain_id, at);

-- Two rows judged not to say one thing (`apart`), or left for the agent to judge (`open`).
CREATE TABLE public.pair_verdicts (
    first_id bigint NOT NULL REFERENCES public.memories(id) ON DELETE CASCADE,
    second_id bigint NOT NULL REFERENCES public.memories(id) ON DELETE CASCADE,
    verdict text NOT NULL CHECK (verdict IN ('apart', 'open')),
    PRIMARY KEY (first_id, second_id)
);
CREATE INDEX pair_verdicts_by_second ON public.pair_verdicts USING btree (second_id);

-- One tending of a brain: its counts, the newest ask it checks, and the newest memory its comparison reached.
CREATE TABLE public.tendings (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    brain_id bigint NOT NULL REFERENCES public.brains(id) ON DELETE CASCADE,
    started_at bigint NOT NULL,
    ended_at bigint,
    counts jsonb DEFAULT '{}' NOT NULL,
    compared_through bigint,
    through_ask bigint DEFAULT 0 NOT NULL
);
CREATE INDEX tendings_by_brain ON public.tendings USING btree (brain_id, started_at);
