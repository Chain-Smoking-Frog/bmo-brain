-- Reading what a row replaced goes by the row that replaced it, once per row of a recall block.
CREATE INDEX memories_by_superseded ON public.memories USING btree (superseded_by) WHERE superseded_by IS NOT NULL;
