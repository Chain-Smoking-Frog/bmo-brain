-- The signals told late that are held back (docs/design.md, 「Schedules」). No row that stands changes.

-- Pairs of a rule's place and a signal's id: each signal told late, in a pause or not, whose turn for that rule has
-- not rung yet.
ALTER TABLE public.schedules ADD COLUMN late jsonb NOT NULL DEFAULT '[]'::jsonb;
