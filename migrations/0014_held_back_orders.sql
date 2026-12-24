-- Who held a live memory back, and what the agent judged of the owner's orders that may contradict each other
-- (docs/design.md, 「Versions」 and 「Order conflict candidates」). No row that stands changes.

-- Who held the row back while it was live; null for a row written `pending` at first and for one never held back.
ALTER TABLE public.memories ADD COLUMN pending_by text;

-- Two orders judged: both can be kept (`together`), or they contradict and their owner was told (`told`), or they
-- were told of and one has changed since, so the pair waits to be judged again (`reopened`).
CREATE TABLE public.order_verdicts (
    first_id bigint NOT NULL REFERENCES public.memories(id) ON DELETE CASCADE,
    second_id bigint NOT NULL REFERENCES public.memories(id) ON DELETE CASCADE,
    verdict text NOT NULL CHECK (verdict IN ('together', 'told', 'reopened')),
    PRIMARY KEY (first_id, second_id)
);
CREATE INDEX order_verdicts_by_second ON public.order_verdicts USING btree (second_id);
