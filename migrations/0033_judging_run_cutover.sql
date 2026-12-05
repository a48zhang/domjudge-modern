-- Publish an effective run under the same submission lock used by batch apply.
-- The filter is rechecked if the lock waits for a concurrent judgement switch.
CREATE OR REPLACE FUNCTION publish_effective_run() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
  cid uuid;
BEGIN
  IF NEW.finished_at IS NOT NULL AND COALESCE(NEW.cpu_time_ms,NEW.wall_time_ms) IS NOT NULL THEN
    SELECT s.contest_id INTO cid
      FROM submissions s JOIN contests c ON c.id=s.contest_id
      WHERE s.active_judging_id=NEW.judging_id AND s.valid AND c.start_time IS NOT NULL
      FOR NO KEY UPDATE OF s;
    IF FOUND THEN
      INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload)
        VALUES(NEW.id,cid,'runs',NEW.id,'create',jsonb_build_object('id',NEW.id));
    END IF;
  END IF;
  RETURN NEW;
END;
$$;
