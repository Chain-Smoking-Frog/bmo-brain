-- A recall indexes the words of the rows still lacking them before it reads: they are found without a scan.
CREATE INDEX memories_unindexed ON public.memories USING btree (brain_id) WHERE words IS NULL;
