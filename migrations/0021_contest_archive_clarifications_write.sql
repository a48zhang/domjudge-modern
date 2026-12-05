-- Persist a staged, locally mapped batch without live authors or clarification events.
CREATE FUNCTION contest_apply_archive_clarifications(
    target_contest uuid, source_contest text, rows jsonb
) RETURNS text
LANGUAGE plpgsql VOLATILE
AS $$
DECLARE
    affected bigint;
BEGIN
    INSERT INTO contest_archive_clarifications AS saved
        (contest_id,source_contest_id,external_id,from_team_id,to_team_id,reply_external_id,
         problem_id,text,occurred_at,contest_time,frame)
    SELECT target_contest,source_contest,r.id,r.from_team_id,r.to_team_id,r.reply_external_id,
           r.problem_id,r.text,r.occurred_at,r.contest_time,r.frame
    FROM jsonb_to_recordset(rows) AS r(id text,from_team_id uuid,to_team_id uuid,reply_external_id text,
                                     problem_id uuid,text text,occurred_at timestamptz,contest_time text,frame jsonb)
    ON CONFLICT (contest_id,source_contest_id,external_id) DO UPDATE SET external_id=excluded.external_id
    WHERE (saved.from_team_id,saved.to_team_id,saved.reply_external_id,saved.problem_id,saved.text,
           saved.occurred_at,saved.contest_time,saved.frame)
       IS NOT DISTINCT FROM
          (excluded.from_team_id,excluded.to_team_id,excluded.reply_external_id,excluded.problem_id,
           excluded.text,excluded.occurred_at,excluded.contest_time,excluded.frame);
    GET DIAGNOSTICS affected = ROW_COUNT;
    IF affected <> jsonb_array_length(rows) THEN
        RAISE SQLSTATE 'DJ001' USING MESSAGE = 'contest archive clarification identity conflict';
    END IF;
    RETURN 'ok';
EXCEPTION WHEN SQLSTATE 'DJ001' THEN
    -- All inserts belonging to the failed batch are already rolled back.
    RETURN 'identity_conflict';
END;
$$;
