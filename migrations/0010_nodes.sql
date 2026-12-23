-- Situations and matters are memory rows marked as nodes, and memories are tied to them by links
-- (docs/design.md, 「Nodes」). No row that stands changes: every one of them is no node.
ALTER TABLE public.memories ADD COLUMN node boolean DEFAULT false NOT NULL;

-- `declared` holds the node's words as a holder declared them, and is null for a link the brain's own writers made.
-- `moved` marks a link a move gave a memory that stood before.
CREATE TABLE public.memory_links (
    memory_id bigint NOT NULL REFERENCES public.memories(id) ON DELETE CASCADE,
    node_id bigint NOT NULL REFERENCES public.memories(id) ON DELETE CASCADE,
    relation text NOT NULL CHECK (relation IN ('calls', 'ends')),
    declared text,
    moved boolean DEFAULT false NOT NULL,
    PRIMARY KEY (memory_id, node_id, relation)
);
CREATE INDEX memory_links_by_node ON public.memory_links USING btree (node_id);

-- A phrasing with a model and no vector is one that model refused to embed.
CREATE TABLE public.node_phrasings (
    node_id bigint NOT NULL REFERENCES public.memories(id) ON DELETE CASCADE,
    text text NOT NULL,
    model text,
    vector real[],
    PRIMARY KEY (node_id, text)
);

-- What a move of memories onto nodes changed, so that it can be undone.
CREATE TABLE public.node_moves (
    run_id text NOT NULL,
    memory_id bigint NOT NULL REFERENCES public.memories(id) ON DELETE CASCADE,
    before jsonb NOT NULL,
    at bigint NOT NULL
);
CREATE INDEX node_moves_by_run ON public.node_moves USING btree (run_id);
CREATE INDEX node_moves_by_memory ON public.node_moves USING btree (memory_id);
