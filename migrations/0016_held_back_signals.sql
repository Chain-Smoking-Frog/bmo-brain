-- The signals a pause holds back (docs/design.md, 「Schedules」). No row that stands changes.

-- The ids of the signals told late in a pause whose turns have not rung yet.
ALTER TABLE public.schedules ADD COLUMN late jsonb NOT NULL DEFAULT '[]'::jsonb;
