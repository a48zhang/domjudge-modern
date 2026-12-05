CREATE FUNCTION contest_team_receipt_status(c contests, at_time timestamptz)
RETURNS text
LANGUAGE sql STABLE PARALLEL SAFE
AS $$
    SELECT CASE
        WHEN (
            c.browsing_open
            AND c.lifecycle IN ('active', 'started', 'frozen', 'ended', 'unfrozen')
            AND c.start_time_enabled
            AND c.start_time <= at_time
        ) IS NOT TRUE THEN 'closed'
        WHEN NOT c.submission_enabled THEN 'paused'
        ELSE 'open'
    END
$$;

CREATE OR REPLACE FUNCTION contest_accepts_team_receipts(c contests, at_time timestamptz)
RETURNS boolean
LANGUAGE sql STABLE PARALLEL SAFE
AS $$
    SELECT contest_team_receipt_status(c, at_time) = 'open'
$$;
