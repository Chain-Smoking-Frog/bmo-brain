-- The further keys a subject is found by (docs/design.md, 「Subjects」): a person joined from several keys keeps
-- one of them as the subject's own and the others here, each naming one subject of its brain and type.
CREATE TABLE public.subject_keys (
    subject_id bigint NOT NULL REFERENCES public.subjects(id) ON DELETE CASCADE,
    brain_id bigint NOT NULL,
    type text NOT NULL,
    key text NOT NULL,
    PRIMARY KEY (brain_id, type, key)
);
CREATE INDEX subject_keys_by_subject ON public.subject_keys USING btree (subject_id);
