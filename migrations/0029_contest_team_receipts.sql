-- The operator can pause intake independently of the scoring deadline.
ALTER TABLE contests ADD COLUMN submission_enabled boolean NOT NULL DEFAULT true;

CREATE FUNCTION contest_accepts_team_receipts(c contests, at_time timestamptz)
RETURNS boolean
LANGUAGE sql STABLE PARALLEL SAFE
AS $$
    SELECT COALESCE(
        c.browsing_open
        AND c.lifecycle IN ('active', 'started', 'frozen', 'ended', 'unfrozen')
        AND c.start_time_enabled
        AND c.start_time <= at_time
        AND c.submission_enabled,
        false
    )
$$;
