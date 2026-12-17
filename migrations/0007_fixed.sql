-- A fixed row may not be overwritten: no new version, merge, status move or brain file's row of its key changes it
-- (docs/design.md, 「Versions」). No row that stands now is fixed.
ALTER TABLE public.memories ADD COLUMN fixed boolean NOT NULL DEFAULT false;
