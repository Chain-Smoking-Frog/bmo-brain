-- A row's words are its text's and its recall condition's (docs/design.md, 「Recall」): the rows carrying a
-- condition are indexed again.
UPDATE public.memories SET words = NULL WHERE recall_condition IS NOT NULL;
