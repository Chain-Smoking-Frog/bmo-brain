-- A memory's recall and release conditions become the situation nodes it is tied to, and the two columns go
-- (docs/design.md, 「Nodes」).

-- The words the columns held, row by row.
CREATE TABLE public.retired_conditions (
    memory_id bigint PRIMARY KEY REFERENCES public.memories(id) ON DELETE CASCADE,
    recall_condition text,
    release_condition text
);
INSERT INTO public.retired_conditions
SELECT id, recall_condition, release_condition FROM public.memories
 WHERE recall_condition IS NOT NULL OR release_condition IS NOT NULL;

-- The live ties the rows lack: a condition whose words no node the row is tied to by it says.
CREATE TEMP TABLE condition_ties ON COMMIT DROP AS
SELECT m.id AS memory_id, m.brain_id, m.type, c.relation, c.words
  FROM public.memories m
 CROSS JOIN LATERAL (VALUES ('calls', m.recall_condition), ('ends', m.release_condition)) AS c(relation, words)
 WHERE NOT m.node AND m.status IN ('active', 'pending') AND btrim(c.words) <> ''
   AND NOT EXISTS (
     SELECT 1 FROM public.memory_links l JOIN public.memories n ON n.id = l.node_id
      WHERE l.memory_id = m.id AND l.relation = c.relation AND lower(n.text) = lower(c.words));

-- A rule whose condition no node of its says stands before every turn.
CREATE TEMP TABLE every_turn ON COMMIT DROP AS
SELECT memory_id, brain_id FROM condition_ties WHERE type = 'rule' AND relation = 'calls';

-- A row a move tied to situation nodes of other words has its condition in those nodes already.
DELETE FROM condition_ties t
 WHERE EXISTS (SELECT 1 FROM public.node_moves v WHERE v.memory_id = t.memory_id)
   AND EXISTS (
     SELECT 1 FROM public.memory_links l JOIN public.memories n ON n.id = l.node_id
      WHERE l.memory_id = t.memory_id AND l.relation = t.relation AND n.type = 'situation'
        AND n.key IS DISTINCT FROM 'node:always');

INSERT INTO public.memories
  (brain_id, key, type, text, status, lineage_id, valid_from, importance, actor_name, labels, created_at, node)
SELECT DISTINCT ON (t.brain_id, lower(t.words))
       t.brain_id, NULL, 'situation', t.words, 'active', 0, now.ms, 5, 'nodes-move', '{}'::jsonb, now.ms, true
  FROM condition_ties t, (SELECT (extract(epoch FROM now()) * 1000)::bigint AS ms) now
 WHERE NOT EXISTS (
   SELECT 1 FROM public.memories n
    WHERE n.brain_id = t.brain_id AND n.node AND n.status = 'active' AND n.type = 'situation'
      AND lower(n.text) = lower(t.words))
 ORDER BY t.brain_id, lower(t.words), t.memory_id;

INSERT INTO public.memories
  (brain_id, key, type, text, status, lineage_id, valid_from, importance, actor_name, labels, created_at, node)
SELECT b.brain_id, 'node:always', 'situation', 'Every turn.', 'active', 0, now.ms, 5, 'nodes-move', '{}'::jsonb,
       now.ms, true
  FROM (SELECT DISTINCT brain_id FROM every_turn) b, (SELECT (extract(epoch FROM now()) * 1000)::bigint AS ms) now
 WHERE NOT EXISTS (
   SELECT 1 FROM public.memories n
    WHERE n.brain_id = b.brain_id AND n.key = 'node:always' AND n.status IN ('active', 'pending'));

UPDATE public.memories SET lineage_id = id WHERE node AND lineage_id = 0;

-- A move's tie is no road to an instruction, so an instruction's is not marked as one.
INSERT INTO public.memory_links (memory_id, node_id, relation, moved)
SELECT t.memory_id, n.id, t.relation, t.type NOT IN ('rule', 'situation')
  FROM condition_ties t
 CROSS JOIN LATERAL (
   SELECT id FROM public.memories n
    WHERE n.brain_id = t.brain_id AND n.node AND n.status = 'active' AND n.type = 'situation'
      AND lower(n.text) = lower(t.words)
    ORDER BY id LIMIT 1) n
ON CONFLICT (memory_id, node_id, relation) DO NOTHING;

INSERT INTO public.memory_links (memory_id, node_id, relation, moved)
SELECT e.memory_id, n.id, 'calls', false
  FROM every_turn e
  JOIN public.memories n ON n.brain_id = e.brain_id AND n.key = 'node:always' AND n.status = 'active'
ON CONFLICT (memory_id, node_id, relation) DO UPDATE SET moved = false;

-- A situation row of before is a rule. Only now, so that none gained the tie of every turn above: a room's row
-- so tied would stand in every room.
UPDATE public.memories SET type = 'rule' WHERE type = 'situation' AND NOT node;

INSERT INTO public.node_phrasings (node_id, text)
SELECT id, text FROM public.memories
 WHERE node AND status = 'active'
ON CONFLICT (node_id, text) DO NOTHING;

-- A row's stems are its text's alone, so those that held a condition's are read again.
UPDATE public.memories SET words = NULL WHERE recall_condition IS NOT NULL;

DROP TRIGGER recall_noted_update ON public.memories;
ALTER TABLE public.memories DROP COLUMN recall_condition, DROP COLUMN release_condition;
CREATE TRIGGER recall_noted_update AFTER UPDATE ON public.memories FOR EACH ROW WHEN (
    old.type IS DISTINCT FROM new.type OR old.status IS DISTINCT FROM new.status
    OR old.importance IS DISTINCT FROM new.importance OR old.created_at IS DISTINCT FROM new.created_at
    OR old.held_by IS DISTINCT FROM new.held_by OR old.node IS DISTINCT FROM new.node
    OR old.key IS DISTINCT FROM new.key OR old.text IS DISTINCT FROM new.text
  ) EXECUTE FUNCTION recall_note_memory();
