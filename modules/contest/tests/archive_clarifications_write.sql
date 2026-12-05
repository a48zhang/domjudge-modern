-- Run on a disposable PostgreSQL database with workspace migrations applied.
BEGIN;
DO $$
DECLARE
    c constant uuid := '019b9afd-9b27-7001-8000-000000000021';
    t constant uuid := '019b9afd-9b27-7002-8000-000000000021';
    source constant text := 'upstream-qualifier';
    batch jsonb;
BEGIN
    INSERT INTO contests(id,external_id,name,lifecycle,history_source_contest_id)
        VALUES(c,c::text,'Archive fixture','finalized',source);
    INSERT INTO teams(id,contest_id,external_id,name) VALUES(t,c,'team:1','Team 1');
    batch := jsonb_build_array(
        jsonb_build_object('id','q:1','from_team_id',t,'text','Private question',
                           'occurred_at','2026-12-01T12:00:00Z','frame','{}'::jsonb),
        jsonb_build_object('id','a:1','to_team_id',t,'reply_external_id','q:1','text','Private reply',
                           'occurred_at','2026-12-01T12:01:00Z','frame','{}'::jsonb),
        jsonb_build_object('id','notice','text','Announcement',
                           'occurred_at','2026-12-01T12:02:00Z','frame','{}'::jsonb)
    );

    IF contest_apply_archive_clarifications(c, source, batch) IS DISTINCT FROM 'ok' THEN
        RAISE EXCEPTION 'Initial write failed';
    END IF;
    IF contest_apply_archive_clarifications(c, source, batch) IS DISTINCT FROM 'ok' THEN
        RAISE EXCEPTION 'Exact replay failed';
    END IF;
    IF contest_apply_archive_clarifications(c, source, '[]') IS DISTINCT FROM 'ok' THEN
        RAISE EXCEPTION 'Empty replay failed';
    END IF;

    IF contest_apply_archive_clarifications(c, source, jsonb_build_array(
        jsonb_build_object('id','new','text','Must not be inserted',
                           'occurred_at','2026-12-01T12:03:00Z','frame','{}'::jsonb),
        (batch->0) || '{"text":"Conflicting replacement"}'::jsonb
    )) IS DISTINCT FROM 'identity_conflict' THEN
        RAISE EXCEPTION 'Conflicting replay was accepted';
    END IF;
    IF (SELECT count(*) FROM contest_archive_clarifications WHERE contest_id=c AND source_contest_id=source) <> 3
       OR NOT EXISTS (SELECT FROM contest_archive_clarifications WHERE contest_id=c AND source_contest_id=source
                      AND external_id='q:1' AND from_team_id=t AND text='Private question')
       OR NOT EXISTS (SELECT FROM contest_archive_clarifications WHERE contest_id=c AND source_contest_id=source
                      AND external_id='a:1' AND to_team_id=t AND reply_external_id='q:1')
       OR EXISTS (SELECT FROM clarifications WHERE contest_id=c) THEN
        RAISE EXCEPTION 'Private reply, original object, or batch rollback violated the archive contract';
    END IF;
END;
$$;
ROLLBACK;
