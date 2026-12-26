-- What a check of an ask settles as needed is kept apart from what a reading picked (docs/design.md, 「Tending」).

-- The memories a check settled as needed, by lineage.
ALTER TABLE public.asks ADD COLUMN verified bigint[] DEFAULT '{}' NOT NULL;

-- A reading judges at most 50 rows, so only the check as it was wrote a longer judgement: it is given up.
UPDATE public.asks SET needed = '{}', passed = '{}', complete = false
 WHERE cardinality(needed) + cardinality(passed) > 50;
