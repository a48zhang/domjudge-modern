-- Distinguish a finalized public archive from a contest explicitly withdrawn.
ALTER TABLE contests ADD COLUMN deactivated_at timestamptz;
WITH last_visibility AS (
  SELECT DISTINCT ON (contest_id) contest_id, created_at, payload->>'lifecycle' AS lifecycle
  FROM events
  WHERE entity_type='contests' AND payload->>'lifecycle' IN ('active','inactive')
  ORDER BY contest_id,id DESC
)
UPDATE contests c SET deactivated_at=v.created_at
FROM last_visibility v
WHERE c.id=v.contest_id AND c.lifecycle IN ('inactive','finalized') AND v.lifecycle='inactive';

ALTER TABLE contests ADD COLUMN browsing_open boolean GENERATED ALWAYS AS (
  lifecycle NOT IN ('draft','inactive') AND deactivated_at IS NULL
) STORED;
