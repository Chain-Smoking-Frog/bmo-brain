-- Takes the held back orders migration out of a database, so the version before it starts again
-- (docs/design.md, 「The schema」). Run it with the service stopped and a backup made.
BEGIN;

-- An order still held back is closed with its reason kept: the version before lets an agent approve it.
UPDATE public.memories
SET status = 'invalidated', valid_to = moment.now, superseded_at = moment.now
FROM (SELECT (extract(epoch FROM now()) * 1000)::bigint AS now) AS moment
WHERE status = 'pending' AND pending_by IS NOT NULL;

ALTER TABLE public.memories DROP COLUMN pending_by;
DROP TABLE public.order_verdicts;

DELETE FROM public._sqlx_migrations WHERE description = 'held back orders';

COMMIT;
