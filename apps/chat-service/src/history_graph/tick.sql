-- Advance exactly one coverage cursor in the same statement that records
-- its pointers. A late event can belong to a much earlier turn.
WITH pending AS MATERIALIZED (
 SELECT turn,covered FROM history_stages WHERE latest>covered ORDER BY covered,turn LIMIT 1
), batch AS MATERIALIZED (
 SELECT id,kind FROM history_events
 WHERE turn=(SELECT turn FROM pending) AND id>(SELECT covered FROM pending)
 ORDER BY id LIMIT 48
)
UPDATE history_stages SET
 covered=(SELECT max(id) FROM batch),
 owner=coalesce((SELECT max(id) FROM batch WHERE kind='user'),owner),
 answer=coalesce((SELECT max(id) FROM batch WHERE kind='assistant'),answer),
 outcome=coalesce((SELECT max(id) FROM batch WHERE kind IN ('run','trial')),outcome)
WHERE turn=(SELECT turn FROM pending);
