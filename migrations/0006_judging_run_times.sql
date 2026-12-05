-- Preserve previously stored rows without claiming to know their completion times.
ALTER TABLE runs ADD COLUMN finished_at timestamptz;
ALTER TABLE runs ALTER COLUMN finished_at SET DEFAULT clock_timestamp();
ALTER TABLE judge_tasks ADD COLUMN first_claim_at timestamptz;

CREATE FUNCTION remember_first_task_claim() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  NEW.first_claim_at := COALESCE(OLD.first_claim_at, clock_timestamp());
  RETURN NEW;
END;
$$;
CREATE TRIGGER judge_task_first_claim_time BEFORE UPDATE OF lease_epoch ON judge_tasks
  FOR EACH ROW WHEN (NEW.lease_epoch > OLD.lease_epoch) EXECUTE FUNCTION remember_first_task_claim();

-- The first compile claim makes the active judgement available before its testcase runs.
CREATE FUNCTION claim_judge_task_with_start(host uuid, actor uuid, start_event uuid)
RETURNS TABLE(id uuid, judging_id uuid, lease_epoch bigint, lease_until timestamptz, kind text, testcase_id text, payload jsonb)
LANGUAGE plpgsql AS $$
DECLARE q record;
BEGIN
  SELECT * INTO q FROM claim_judge_task(host,actor);
  IF NOT FOUND THEN RETURN; END IF;
  IF q.kind='compile' AND q.lease_epoch=1 THEN
    INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload)
      SELECT start_event,s.contest_id,'judgings',j.id,'create',
        jsonb_build_object('id',j.id,'submission_id',s.id,'verdict',NULL)
      FROM judgings j JOIN submissions s ON s.active_judging_id=j.id
      WHERE j.id=q.judging_id AND s.valid AND s.contest_id IS NOT NULL;
  END IF;
  RETURN QUERY SELECT q.id,q.judging_id,q.lease_epoch,q.lease_until,q.kind,q.testcase_id,q.payload;
END;
$$;

-- Initial/effective judgements publish testcase rows as they commit.
-- Candidate results are withheld until their batch has been applied.
CREATE FUNCTION publish_effective_run() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF NEW.finished_at IS NOT NULL AND COALESCE(NEW.cpu_time_ms,NEW.wall_time_ms) IS NOT NULL THEN
    INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload)
      SELECT NEW.id,s.contest_id,'runs',NEW.id,'create',jsonb_build_object('id',NEW.id)
      FROM submissions s JOIN contests c ON c.id=s.contest_id
      WHERE s.active_judging_id=NEW.judging_id AND s.valid AND c.start_time IS NOT NULL;
  END IF;
  RETURN NEW;
END;
$$;
CREATE TRIGGER publish_effective_judging_run AFTER INSERT ON runs
  FOR EACH ROW EXECUTE FUNCTION publish_effective_run();

-- Newly visible run notifications receive fresh app-generated UUIDv7 tokens at apply.
CREATE FUNCTION apply_judging_batch_with_runs(batch uuid, judgement_events jsonb, batch_event uuid, run_events jsonb, retired_events jsonb DEFAULT '{}'::jsonb)
RETURNS boolean LANGUAGE plpgsql AS $$
BEGIN
  PERFORM 1 FROM rejudgings WHERE id=batch AND status='staged' FOR UPDATE;
  IF NOT FOUND OR EXISTS(SELECT FROM judgings WHERE rejudging_id=batch AND status<>'done') THEN RETURN false; END IF;
  PERFORM s.id FROM submissions s WHERE EXISTS(
    SELECT FROM judgings j WHERE j.rejudging_id=batch AND j.submission_id=s.id
  ) ORDER BY s.id FOR UPDATE;

  -- Final candidates are immutable now; do not cut over if the caller's app-generated
  -- IDs were collected while a final task or another effective batch was committing.
  IF EXISTS (
    WITH chosen AS (
      SELECT DISTINCT ON(submission_id) id FROM judgings WHERE rejudging_id=batch
      ORDER BY submission_id,repeat_index DESC
    )
    SELECT FROM chosen j JOIN runs r ON r.judging_id=j.id
    WHERE r.finished_at IS NOT NULL AND COALESCE(r.cpu_time_ms,r.wall_time_ms) IS NOT NULL
      AND NOT run_events ? r.id::text
  ) THEN RETURN false; END IF;
  IF EXISTS (
    SELECT FROM submissions s JOIN runs r ON r.judging_id=s.active_judging_id
    WHERE EXISTS(SELECT FROM judgings j WHERE j.rejudging_id=batch AND j.submission_id=s.id)
      AND EXISTS(SELECT FROM events e WHERE e.entity_type='runs' AND e.entity_id=r.id AND e.op='create')
      AND NOT retired_events ? r.id::text
  ) THEN RETURN false; END IF;
  INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload)
    SELECT (retired_events->>r.id::text)::uuid,s.contest_id,'runs',r.id,'delete','{}'
    FROM submissions s JOIN runs r ON r.judging_id=s.active_judging_id
    WHERE retired_events ? r.id::text
      AND EXISTS(SELECT FROM judgings j WHERE j.rejudging_id=batch AND j.submission_id=s.id);
  IF NOT apply_judging_batch(batch,judgement_events,batch_event) THEN
    RAISE EXCEPTION 'completed staged batch could not be atomically applied';
  END IF;
  INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload)
    SELECT (run_events->>r.id::text)::uuid,s.contest_id,'runs',r.id,'create',jsonb_build_object('id',r.id)
    FROM judgings j JOIN submissions s ON s.active_judging_id=j.id
      JOIN contests c ON c.id=s.contest_id JOIN runs r ON r.judging_id=j.id
    WHERE j.rejudging_id=batch AND s.valid AND c.start_time IS NOT NULL
      AND r.finished_at IS NOT NULL AND COALESCE(r.cpu_time_ms,r.wall_time_ms) IS NOT NULL;
  RETURN true;
END;
$$;
