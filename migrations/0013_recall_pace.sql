-- What a recall holds in the process is kept to the store by the rows changed since it last looked, and each
-- recall's times are kept (docs/design.md, 「Recall」). No row that stands changes.

-- One row changed of what a recall reads, under the transaction that changed it. No foreign key to the brain:
-- deleting a brain writes here through the triggers.
CREATE TABLE public.recall_changes (
    xid xid8 DEFAULT pg_current_xact_id() NOT NULL,
    brain_id bigint NOT NULL,
    row_id bigint NOT NULL
);
CREATE INDEX recall_changes_by_brain ON public.recall_changes USING btree (brain_id, xid);

CREATE TABLE public.recall_times (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    brain_id bigint NOT NULL REFERENCES public.brains(id) ON DELETE CASCADE,
    at bigint NOT NULL,
    purpose text NOT NULL,
    total_ms bigint NOT NULL,
    reading_ms bigint NOT NULL,
    embedding_ms bigint NOT NULL,
    ranking_ms bigint NOT NULL,
    choosing_ms bigint NOT NULL,
    to_rank integer NOT NULL,
    ranked integer NOT NULL,
    by_meaning boolean,
    outcome text NOT NULL
);
CREATE INDEX recall_times_by_time ON public.recall_times USING btree (at);

CREATE FUNCTION public.recall_note_memory() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'INSERT' THEN
        INSERT INTO public.recall_changes (brain_id, row_id) VALUES (NEW.brain_id, NEW.id);
    ELSE
        INSERT INTO public.recall_changes (brain_id, row_id) VALUES (OLD.brain_id, OLD.id);
        IF TG_OP = 'UPDATE' AND NEW.brain_id <> OLD.brain_id THEN
            INSERT INTO public.recall_changes (brain_id, row_id) VALUES (NEW.brain_id, NEW.id);
        END IF;
    END IF;
    RETURN NULL;
END $$;

CREATE TRIGGER recall_noted AFTER INSERT OR DELETE ON public.memories
    FOR EACH ROW EXECUTE FUNCTION public.recall_note_memory();

-- A use and the word index change nothing a recall holds, so neither is noted.
CREATE TRIGGER recall_noted_update AFTER UPDATE ON public.memories
    FOR EACH ROW WHEN (
        (OLD.type, OLD.status, OLD.importance, OLD.created_at, OLD.held_by, OLD.node, OLD.key, OLD.text,
         OLD.recall_condition, OLD.brain_id)
        IS DISTINCT FROM
        (NEW.type, NEW.status, NEW.importance, NEW.created_at, NEW.held_by, NEW.node, NEW.key, NEW.text,
         NEW.recall_condition, NEW.brain_id))
    EXECUTE FUNCTION public.recall_note_memory();

-- A subject or a tie is noted under its memory. One deleted with its memory finds no brain and notes nothing:
-- the memory's own trigger noted it.
CREATE FUNCTION public.recall_note_child() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    touched bigint[] := '{}';
BEGIN
    IF TG_OP <> 'INSERT' THEN
        touched := touched || OLD.memory_id;
    END IF;
    IF TG_OP <> 'DELETE' THEN
        touched := touched || NEW.memory_id;
    END IF;
    INSERT INTO public.recall_changes (brain_id, row_id)
        SELECT m.brain_id, m.id FROM public.memories m WHERE m.id = ANY(touched);
    RETURN NULL;
END $$;

CREATE TRIGGER recall_noted AFTER INSERT OR UPDATE OR DELETE ON public.memory_subjects
    FOR EACH ROW EXECUTE FUNCTION public.recall_note_child();
CREATE TRIGGER recall_noted AFTER INSERT OR UPDATE OR DELETE ON public.memory_links
    FOR EACH ROW EXECUTE FUNCTION public.recall_note_child();

CREATE FUNCTION public.recall_note_phrasing() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    touched bigint[] := '{}';
BEGIN
    IF TG_OP <> 'INSERT' THEN
        touched := touched || OLD.node_id;
    END IF;
    IF TG_OP <> 'DELETE' THEN
        touched := touched || NEW.node_id;
    END IF;
    INSERT INTO public.recall_changes (brain_id, row_id)
        SELECT m.brain_id, m.id FROM public.memories m WHERE m.id = ANY(touched);
    RETURN NULL;
END $$;

CREATE TRIGGER recall_noted AFTER INSERT OR UPDATE OR DELETE ON public.node_phrasings
    FOR EACH ROW EXECUTE FUNCTION public.recall_note_phrasing();
