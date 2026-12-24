-- Takes the held back orders and the held back signals migrations out of a database, so the version before them
-- starts again (docs/design.md, 「The schema」). Run it with the service stopped and a backup made.
BEGIN;

-- An order still held back is closed with its reason kept: the version before lets an agent approve it.
UPDATE public.memories
SET status = 'invalidated', valid_to = moment.now, superseded_at = moment.now
FROM (SELECT (extract(epoch FROM now()) * 1000)::bigint AS now) AS moment
WHERE status = 'pending' AND pending_by IS NOT NULL;

ALTER TABLE public.memories DROP COLUMN pending_by;
DROP TABLE public.order_verdicts;
-- A database the held back signals never reached has no such column.
ALTER TABLE public.schedules DROP COLUMN IF EXISTS late;

DELETE FROM public._sqlx_migrations WHERE description IN ('held back orders', 'held back signals');

COMMIT;
