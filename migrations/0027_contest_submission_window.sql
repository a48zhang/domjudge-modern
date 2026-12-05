-- The contest row and clock together define the single team intake window.
CREATE FUNCTION contest_accepts_submissions(c contests, at_time timestamptz)
RETURNS boolean
LANGUAGE sql STABLE PARALLEL SAFE
AS $$
    SELECT COALESCE(
        c.browsing_open
        AND c.lifecycle IN ('active', 'started', 'frozen')
        AND c.start_time_enabled
        AND c.start_time <= at_time
        AND (c.end_time IS NULL OR at_time < c.end_time),
        false
    )
$$;
