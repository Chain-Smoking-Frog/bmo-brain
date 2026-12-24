-- A brain made unlisted is left out of a listing that names no agent's key (docs/design.md,
-- 「Whose a brain is」). Every brain that stands is listed.
ALTER TABLE public.brains ADD COLUMN listed boolean DEFAULT true NOT NULL;
