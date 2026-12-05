-- The archive orchestrator calls this after staging source bytes.
-- A non-ok result has not written any judging-history rows.
CREATE FUNCTION import_judging_archive_history(
    target_contest uuid, source_contest text, batch jsonb
) RETURNS text
LANGUAGE plpgsql VOLATILE
AS $$
DECLARE
    affected bigint;
BEGIN
    IF EXISTS (
        SELECT FROM jsonb_to_recordset(batch->'submissions') AS supplied(team_id uuid)
        WHERE NOT EXISTS (SELECT FROM teams WHERE contest_id=target_contest AND id=supplied.team_id)
    ) THEN
        RETURN 'unknown_team_mapping';
    END IF;
    INSERT INTO judging_history_submissions AS saved
            (contest_id,source_contest_id,external_id,team_id,problem_id,language_id,entry_point,submitted_at,files,effective_judgement_id,frame)
         SELECT target_contest,source_contest,r.external_id,r.team_id,r.problem_id,r.language_id,r.entry_point,r.submitted_at,r.files,r.effective_judgement_id,r.frame
         FROM jsonb_to_recordset(batch->'submissions') AS r(external_id text,team_id uuid,problem_id uuid,language_id uuid,entry_point text,
                                         submitted_at timestamptz,files jsonb,effective_judgement_id text,frame jsonb)
         ON CONFLICT (contest_id,source_contest_id,external_id) DO UPDATE SET external_id=excluded.external_id
         WHERE (saved.team_id,saved.problem_id,saved.language_id,saved.entry_point,saved.submitted_at,saved.files,saved.effective_judgement_id,saved.frame)
           IS NOT DISTINCT FROM (excluded.team_id,excluded.problem_id,excluded.language_id,excluded.entry_point,excluded.submitted_at,
                                 excluded.files,excluded.effective_judgement_id,excluded.frame);
    GET DIAGNOSTICS affected = ROW_COUNT;
    IF affected <> jsonb_array_length(batch->'submissions') THEN
        RAISE SQLSTATE 'DJ001' USING MESSAGE = 'judging history identity conflict';
    END IF;

    INSERT INTO judging_history_judgements AS saved
            (contest_id,source_contest_id,external_id,submission_id,verdict,score,started_at,finished_at,frame)
         SELECT target_contest,source_contest,r.external_id,r.submission_id,r.verdict,r.score,r.started_at,r.finished_at,r.frame
         FROM jsonb_to_recordset(batch->'judgements') AS r(external_id text,submission_id text,verdict text,score double precision,
                                         started_at timestamptz,finished_at timestamptz,frame jsonb)
         ON CONFLICT (contest_id,source_contest_id,external_id) DO UPDATE SET external_id=excluded.external_id
         WHERE (saved.submission_id,saved.verdict,saved.score,saved.started_at,saved.finished_at,saved.frame)
           IS NOT DISTINCT FROM (excluded.submission_id,excluded.verdict,excluded.score,excluded.started_at,excluded.finished_at,excluded.frame);
    GET DIAGNOSTICS affected = ROW_COUNT;
    IF affected <> jsonb_array_length(batch->'judgements') THEN
        RAISE SQLSTATE 'DJ001' USING MESSAGE = 'judging history identity conflict';
    END IF;

    INSERT INTO judging_history_runs AS saved
            (contest_id,source_contest_id,external_id,judgement_id,ordinal,verdict,run_time,finished_at,frame)
         SELECT target_contest,source_contest,r.external_id,r.judgement_id,r.ordinal,r.verdict,r.run_time,r.finished_at,r.frame
         FROM jsonb_to_recordset(batch->'runs') AS r(external_id text,judgement_id text,ordinal integer,verdict text,run_time double precision,
                                         finished_at timestamptz,frame jsonb)
         ON CONFLICT (contest_id,source_contest_id,external_id) DO UPDATE SET external_id=excluded.external_id
         WHERE (saved.judgement_id,saved.ordinal,saved.verdict,saved.run_time,saved.finished_at,saved.frame)
           IS NOT DISTINCT FROM (excluded.judgement_id,excluded.ordinal,excluded.verdict,excluded.run_time,excluded.finished_at,excluded.frame);
    GET DIAGNOSTICS affected = ROW_COUNT;
    IF affected <> jsonb_array_length(batch->'runs') THEN
        RAISE SQLSTATE 'DJ001' USING MESSAGE = 'judging history identity conflict';
    END IF;
    SET CONSTRAINTS judging_history_effective_judgement IMMEDIATE;
    SET CONSTRAINTS judging_history_effective_judgement DEFERRED;
    RETURN 'ok';
EXCEPTION WHEN SQLSTATE 'DJ001' THEN
    -- Entering this handler has rolled back all changes in the function block.
    RETURN 'identity_conflict';
END;
$$;
