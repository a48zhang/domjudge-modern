CREATE TABLE submissions (
  id uuid PRIMARY KEY,
  contest_id uuid,
  scope_type text NOT NULL DEFAULT 'contest',
  reference_path text,
  expected_verdicts jsonb,
  problem_id uuid NOT NULL REFERENCES problems,
  problem_version_id uuid NOT NULL REFERENCES problem_versions,
  team_id uuid,
  user_id uuid NOT NULL REFERENCES users,
  language_id uuid NOT NULL REFERENCES languages,
  entry_point text,
  files_manifest jsonb NOT NULL,
  active_judging_id uuid,
  valid boolean NOT NULL DEFAULT true,
  created_at timestamptz NOT NULL DEFAULT now(),
  tenant_id uuid
);
CREATE INDEX submissions_contest ON submissions(contest_id, valid, created_at);
CREATE UNIQUE INDEX submissions_reference ON submissions(problem_version_id,reference_path) WHERE reference_path IS NOT NULL;
CREATE TABLE rejudgings (
  id uuid PRIMARY KEY,
  reason text NOT NULL,
  status text NOT NULL DEFAULT 'staged' CHECK(status IN ('staged','applied','cancelled')),
  filter jsonb NOT NULL DEFAULT '{}',
  auto_apply boolean NOT NULL DEFAULT false,
  repeat_count integer NOT NULL DEFAULT 1 CHECK (repeat_count > 0),
  tenant_id uuid
);
CREATE TABLE judgings (
  id uuid PRIMARY KEY,
  submission_id uuid NOT NULL REFERENCES submissions,
  rejudging_id uuid REFERENCES rejudgings,
  repeat_index integer NOT NULL DEFAULT 0,
  baseline_judging_id uuid REFERENCES judgings,
  status text NOT NULL DEFAULT 'pending' CHECK(status IN ('pending','running','done','cancelled')),
  priority integer NOT NULL DEFAULT 0,
  lazy boolean NOT NULL DEFAULT false,
  verdict text,
  score double precision,
  score_config jsonb,
  max_time_ms bigint,
  max_mem_kb bigint,
  compile_output text,
  build_artifact_key text,
  finished_at timestamptz,
  tenant_id uuid,
  UNIQUE(rejudging_id,submission_id,repeat_index)
);
ALTER TABLE submissions ADD FOREIGN KEY(active_judging_id) REFERENCES judgings DEFERRABLE INITIALLY DEFERRED;
CREATE INDEX judgings_submission ON judgings(submission_id);
CREATE TABLE judgehosts (
  id uuid PRIMARY KEY,
  user_id uuid NOT NULL REFERENCES users,
  hostname text NOT NULL UNIQUE,
  enabled boolean NOT NULL DEFAULT true,
  restrictions jsonb NOT NULL DEFAULT '{}',
  parallel_slots integer NOT NULL DEFAULT 1 CHECK(parallel_slots > 0),
  last_heartbeat timestamptz,
  tenant_id uuid
);
CREATE TABLE judge_tasks (
  id uuid PRIMARY KEY,
  judging_id uuid NOT NULL REFERENCES judgings,
  kind text NOT NULL CHECK(kind IN ('compile','testcase')),
  testcase_id text,
  ordinal integer NOT NULL DEFAULT 0,
  status text NOT NULL DEFAULT 'blocked' CHECK(status IN ('blocked','pending','running','done','skipped','cancelled')),
  worker_id uuid REFERENCES judgehosts,
  lease_until timestamptz,
  lease_epoch bigint NOT NULL DEFAULT 0,
  payload jsonb NOT NULL,
  result jsonb,
  tenant_id uuid,
  CHECK ((kind = 'compile') = (testcase_id IS NULL)),
  UNIQUE NULLS NOT DISTINCT(judging_id, testcase_id)
);
CREATE INDEX judge_tasks_claim ON judge_tasks(status, lease_until, judging_id);
CREATE TABLE runs (
  id uuid PRIMARY KEY,
  task_id uuid NOT NULL UNIQUE REFERENCES judge_tasks,
  judging_id uuid NOT NULL REFERENCES judgings,
  testcase_id text NOT NULL,
  testcase_hash text,
  verdict text NOT NULL,
  score double precision,
  score_multiplier double precision,
  cpu_time_ms bigint,
  wall_time_ms bigint,
  mem_kb bigint,
  output_diff_key text,
  tenant_id uuid
);
CREATE INDEX runs_judging ON runs(judging_id);
CREATE TABLE internal_errors (
  id uuid PRIMARY KEY,
  judgehost_id uuid REFERENCES judgehosts,
  problem_id uuid REFERENCES problems,
  description text NOT NULL,
  scope text CHECK(scope IN ('host','problem')),
  resolved boolean NOT NULL DEFAULT false,
  tenant_id uuid
);

ALTER TABLE judgings ADD COLUMN parallel_tasks boolean NOT NULL DEFAULT true;
CREATE TABLE submission_blobs (
  user_id uuid NOT NULL REFERENCES users,
  sha256 text NOT NULL,
  size_bytes integer NOT NULL,
  PRIMARY KEY(user_id, sha256)
);
CREATE INDEX judge_tasks_worker ON judge_tasks(worker_id, lease_until) WHERE status='running';

-- A group dependency has three states: incomplete (NULL), all accepted (true), failed (false).
CREATE FUNCTION judge_test_group_passed(jid uuid, group_path text) RETURNS boolean LANGUAGE sql STABLE AS $$
 SELECT CASE WHEN count(*)=0 THEN false
        WHEN bool_or(q.status='skipped' OR (q.status='done' AND q.result->>'verdict'<>'AC')) THEN false
        WHEN bool_and(q.status='done' AND q.result->>'verdict'='AC') THEN true END
 FROM judge_tasks q WHERE q.judging_id=jid AND q.kind='testcase'
   AND (q.payload->>'group'=group_path OR starts_with(q.payload->>'group',group_path||'/'))
$$;

CREATE FUNCTION open_scoring_tasks(jid uuid, config jsonb) RETURNS void LANGUAGE plpgsql AS $$
DECLARE n integer;
BEGIN
  LOOP
    UPDATE judge_tasks q SET status='skipped'
    WHERE q.judging_id=jid AND q.status='blocked' AND EXISTS(
      SELECT FROM jsonb_each(config) g CROSS JOIN jsonb_array_elements_text(g.value->'requires') d(dependency)
      WHERE (q.payload->>'group'=g.key OR starts_with(q.payload->>'group',g.key||'/'))
        AND judge_test_group_passed(jid,d.dependency) IS FALSE
    );
    GET DIAGNOSTICS n=ROW_COUNT;
    EXIT WHEN n=0;
  END LOOP;
  UPDATE judge_tasks q SET status='pending'
  WHERE q.judging_id=jid AND q.status='blocked' AND NOT EXISTS(
    SELECT FROM jsonb_each(config) g CROSS JOIN jsonb_array_elements_text(g.value->'requires') d(dependency)
    WHERE (q.payload->>'group'=g.key OR starts_with(q.payload->>'group',g.key||'/'))
      AND judge_test_group_passed(jid,d.dependency) IS DISTINCT FROM true
  );
END;
$$;

CREATE FUNCTION scoring_group_value(jid uuid, group_path text, config jsonb)
RETURNS double precision LANGUAGE plpgsql STABLE AS $$
DECLARE
  meta jsonb := config->group_path;
  max_score double precision := (meta->>'max')::double precision;
  mode text := meta->>'mode';
  aggregation text := meta->>'aggregation';
  item double precision;
  overall double precision;
  count_items bigint;
  c record;
BEGIN
  IF EXISTS(SELECT FROM jsonb_array_elements_text(meta->'requires') d(dependency)
            WHERE judge_test_group_passed(jid,d.dependency) IS DISTINCT FROM true)
  THEN RETURN 0; END IF;

  IF aggregation='pass-fail' THEN
    IF EXISTS(SELECT FROM judge_tasks q WHERE q.judging_id=jid AND q.kind='testcase'
      AND (q.payload->>'group'=group_path OR starts_with(q.payload->>'group',group_path||'/'))
      AND ((q.result->'score' IS NOT NULL AND q.result->'score'<>'null') OR
           (q.result->'score_multiplier' IS NOT NULL AND q.result->'score_multiplier'<>'null')))
    THEN RETURN NULL; END IF;
    IF judge_test_group_passed(jid,group_path) THEN RETURN max_score; ELSE RETURN 0; END IF;
  END IF;
  IF aggregation NOT IN ('sum','min') OR aggregation IS NULL THEN RETURN NULL; END IF;
  SELECT count(*) INTO count_items FROM judge_tasks q
    WHERE q.judging_id=jid AND q.kind='testcase' AND q.payload->>'group'=group_path;
  FOR c IN
    SELECT key AS child, NULL::jsonb AS result, '' AS status FROM jsonb_each(config)
       WHERE starts_with(key,group_path||'/') AND strpos(substr(key,length(group_path)+2),'/')=0
    UNION ALL
    SELECT NULL, q.result, q.status FROM judge_tasks q
      WHERE q.judging_id=jid AND q.kind='testcase' AND q.payload->>'group'=group_path
  LOOP
    IF c.child IS NOT NULL THEN
      item:=scoring_group_value(jid,c.child,config);
    ELSIF c.status='skipped' OR c.result->>'verdict'<>'AC' THEN
      IF c.result->>'score' IS NOT NULL OR c.result->>'score_multiplier' IS NOT NULL THEN RETURN NULL; END IF;
      item:=0;
    ELSIF mode='absolute' AND c.result->>'score_multiplier' IS NULL THEN
      item:=(c.result->>'score')::double precision;
    ELSIF mode='relative' AND c.result->>'score' IS NULL AND (c.result->>'score_multiplier')::double precision BETWEEN 0 AND 1 THEN
      item:=(c.result->>'score_multiplier')::double precision * CASE WHEN aggregation='sum' THEN max_score/count_items ELSE max_score END;
    ELSIF mode='none' AND c.result->>'score' IS NULL AND c.result->>'score_multiplier' IS NULL THEN
      item:=CASE WHEN aggregation='sum' THEN max_score/count_items ELSE max_score END;
    ELSE RETURN NULL;
    END IF;
    IF item IS NULL OR item<0 OR (c.child IS NULL AND item>CASE WHEN aggregation='sum' THEN max_score/count_items ELSE max_score END) THEN
      RETURN NULL;
    END IF;
    overall:=CASE WHEN overall IS NULL THEN item WHEN aggregation='sum' THEN overall+item ELSE least(overall,item) END;
  END LOOP;
  IF overall>max_score THEN RETURN NULL; END IF;
  RETURN COALESCE(overall,0);
END;
$$;

-- All result writers serialize only on the judgment whose state they update.
-- A function invocation is one atomic SQL statement from the application.
CREATE FUNCTION complete_judge_task(
  task uuid, host uuid, actor uuid, epoch bigint, details jsonb, run_uuid uuid, event_uuid uuid, error_uuid uuid DEFAULT NULL
) RETURNS text LANGUAGE plpgsql AS $$
DECLARE
  g judgings%ROWTYPE;
  t judge_tasks%ROWTYPE;
  v text := details->>'verdict';
  effective uuid;
  cid uuid;
  final_verdict text;
  final_score double precision;
  emitted_error uuid;
BEGIN
  SELECT j.* INTO g FROM judgings j JOIN judge_tasks q ON q.judging_id=j.id
    WHERE q.id=task FOR UPDATE OF j;
  IF NOT FOUND THEN RETURN 'stale'; END IF;
  UPDATE judge_tasks
     SET status='done', result=details
   WHERE id=task AND worker_id=host AND lease_epoch=epoch AND status='running' AND lease_until>clock_timestamp()
     AND EXISTS (SELECT FROM judgehosts h WHERE h.id=host AND h.user_id=actor AND h.enabled)
     AND g.status IN ('pending','running')
   RETURNING * INTO t;
  IF NOT FOUND THEN
    IF EXISTS (SELECT FROM judge_tasks q JOIN judgehosts h ON h.id=q.worker_id
      WHERE q.id=task AND q.status='done' AND q.worker_id=host AND q.lease_epoch=epoch
        AND h.user_id=actor AND q.result=details) THEN RETURN 'duplicate'; END IF;
    RETURN 'stale';
  END IF;

  IF v='JE' THEN
    INSERT INTO internal_errors(id,judgehost_id,problem_id,description,scope)
    SELECT COALESCE(error_uuid,run_uuid),host,s.problem_id,
      COALESCE(NULLIF(details->>'internal_error',''),NULLIF(details->>'compile_output',''),'Runner reported an internal error'),
      details->>'internal_error_scope'
    FROM submissions s WHERE s.id=g.submission_id RETURNING id INTO emitted_error;
    IF details->>'internal_error_scope'='host' THEN
      UPDATE judgehosts SET enabled=false WHERE id=host;
    END IF;
  END IF;

  IF t.kind='compile' THEN
    UPDATE judgings SET compile_output=details->>'compile_output', build_artifact_key=details->>'artifact_key'
      WHERE id=g.id;
    IF v <> 'AC' THEN
      UPDATE judge_tasks SET status='skipped' WHERE judging_id=g.id AND status='blocked';
      final_verdict := v;
    ELSIF g.score_config IS NOT NULL THEN
      PERFORM open_scoring_tasks(g.id,g.score_config);
    ELSIF g.lazy OR NOT g.parallel_tasks THEN
      UPDATE judge_tasks SET status='pending' WHERE id=(
        SELECT id FROM judge_tasks WHERE judging_id=g.id AND status='blocked' ORDER BY ordinal LIMIT 1
      );
    ELSE
      UPDATE judge_tasks SET status='pending' WHERE judging_id=g.id AND status='blocked';
    END IF;
  ELSE
    INSERT INTO runs(id, task_id, judging_id, testcase_id, testcase_hash, verdict, score, score_multiplier, cpu_time_ms, wall_time_ms, mem_kb, output_diff_key)
      VALUES(run_uuid,task,g.id,t.testcase_id,t.payload->>'input_sha256',v,
          (details->>'score')::double precision,(details->>'score_multiplier')::double precision,
          (details->>'cpu_time_ms')::bigint,(details->>'wall_time_ms')::bigint,
          (details->>'mem_kb')::bigint,details->>'output_diff_key');
    IF g.score_config IS NOT NULL THEN
      PERFORM open_scoring_tasks(g.id,g.score_config);
    ELSIF g.lazy AND v <> 'AC' THEN
      UPDATE judge_tasks SET status='skipped' WHERE judging_id=g.id AND status='blocked';
    ELSIF g.lazy OR NOT g.parallel_tasks THEN
      UPDATE judge_tasks SET status='pending' WHERE id=(
        SELECT id FROM judge_tasks WHERE judging_id=g.id AND status='blocked' ORDER BY ordinal LIMIT 1
      );
    END IF;
  END IF;

  IF NOT EXISTS(SELECT FROM judge_tasks WHERE judging_id=g.id AND status IN ('blocked','pending','running')) THEN
    IF final_verdict IS NULL THEN
      SELECT r.verdict INTO final_verdict FROM runs r JOIN judge_tasks q ON q.id=r.task_id
       WHERE r.judging_id=g.id AND r.verdict <> 'AC' ORDER BY (r.verdict='JE') DESC,q.ordinal LIMIT 1;
      final_verdict := COALESCE(final_verdict,'AC');
    END IF;
    IF g.score_config IS NOT NULL AND final_verdict NOT IN ('JE','CE') THEN
      final_score:=scoring_group_value(g.id,'data/secret',g.score_config);
      IF final_score IS NULL THEN
        final_verdict:='JE';
        INSERT INTO internal_errors(id,judgehost_id,problem_id,description,scope)
        SELECT COALESCE(error_uuid,run_uuid),host,s.problem_id,'Invalid scorer feedback or configuration','problem'
        FROM submissions s WHERE s.id=g.submission_id RETURNING id INTO emitted_error;
      END IF;
    END IF;
    UPDATE judgings SET status='done', verdict=final_verdict,score=final_score,
      max_time_ms=(SELECT max(cpu_time_ms) FROM runs WHERE judging_id=g.id),
      max_mem_kb=(SELECT max(mem_kb) FROM runs WHERE judging_id=g.id), finished_at=clock_timestamp()
      WHERE id=g.id;
    SELECT active_judging_id,contest_id INTO effective,cid FROM submissions WHERE id=g.submission_id FOR UPDATE;
    IF effective=g.id THEN
      INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload)
        VALUES(event_uuid,cid,'judgings',g.id,'update',jsonb_build_object('id',g.id,'submission_id',g.submission_id,'verdict',final_verdict,'score',final_score));
    END IF;
  END IF;
  IF emitted_error IS NOT NULL THEN
    INSERT INTO events(id,entity_type,entity_id,op,payload)
      VALUES(emitted_error,'internal_errors',emitted_error,'create',jsonb_build_object('id',emitted_error,'resolved',false));
  END IF;
  RETURN 'accepted';
END;
$$;

CREATE FUNCTION expand_full_judging(sid uuid) RETURNS boolean LANGUAGE plpgsql AS $$
DECLARE g judgings%ROWTYPE;
BEGIN
  SELECT j.* INTO g FROM judgings j JOIN submissions s ON s.active_judging_id=j.id WHERE s.id=sid FOR UPDATE OF j;
  IF NOT FOUND OR NOT g.lazy OR g.status='cancelled' THEN RETURN false; END IF;
  UPDATE judgings SET lazy=false,status='running' WHERE id=g.id;
  UPDATE judge_tasks SET status=CASE WHEN g.parallel_tasks THEN 'pending' ELSE 'blocked' END
    WHERE judging_id=g.id AND status IN ('blocked','skipped')
      AND EXISTS(SELECT FROM judge_tasks WHERE judging_id=g.id AND kind='compile' AND result->>'verdict'='AC');
  IF NOT g.parallel_tasks AND NOT EXISTS(SELECT FROM judge_tasks WHERE judging_id=g.id AND status IN ('pending','running')) THEN
    UPDATE judge_tasks SET status='pending' WHERE id=(
      SELECT id FROM judge_tasks WHERE judging_id=g.id AND status='blocked' ORDER BY ordinal LIMIT 1);
  END IF;
  IF NOT EXISTS(SELECT FROM judge_tasks WHERE judging_id=g.id AND status IN ('pending','running','blocked')) THEN
    UPDATE judgings SET status=g.status WHERE id=g.id;
  END IF;
  RETURN true;
END;
$$;

CREATE FUNCTION apply_judging_batch(batch uuid, event_map jsonb, batch_event uuid DEFAULT NULL) RETURNS boolean LANGUAGE plpgsql AS $$
DECLARE b rejudgings%ROWTYPE;
BEGIN
  SELECT * INTO b FROM rejudgings WHERE id=batch FOR UPDATE;
  IF NOT FOUND OR b.status<>'staged' THEN RETURN false; END IF;
  IF NOT EXISTS(SELECT FROM judgings WHERE rejudging_id=batch)
    OR EXISTS(SELECT FROM judgings WHERE rejudging_id=batch AND status<>'done')
  THEN RETURN false; END IF;
  WITH chosen AS (
    SELECT DISTINCT ON(j.submission_id) j.id,j.submission_id,j.verdict,j.score
      FROM judgings j WHERE j.rejudging_id=batch ORDER BY j.submission_id,j.repeat_index DESC
  ), changed AS (
    UPDATE submissions s SET active_judging_id=c.id FROM chosen c WHERE s.id=c.submission_id
      RETURNING s.id,s.contest_id,c.id AS judging_id,c.verdict,c.score
  )
  INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload)
    SELECT (event_map->>id::text)::uuid,contest_id,'judgings',judging_id,'update',
      jsonb_build_object('id',judging_id,'submission_id',id,'verdict',verdict,'score',score)
      FROM changed;
  UPDATE rejudgings SET status='applied' WHERE id=batch;
  IF batch_event IS NOT NULL THEN
    INSERT INTO events(id,entity_type,entity_id,op,payload)
      VALUES(batch_event,'rejudgings',batch,'update',jsonb_build_object('id',batch,'status','applied'));
  END IF;
  RETURN true;
END;
$$;

CREATE FUNCTION cancel_judging_batch(batch uuid, batch_event uuid DEFAULT NULL) RETURNS boolean LANGUAGE plpgsql AS $$
BEGIN
  UPDATE rejudgings SET status='cancelled' WHERE id=batch AND status='staged';
  IF NOT FOUND THEN RETURN false; END IF;
  UPDATE judgings SET status='cancelled' WHERE rejudging_id=batch AND status<>'done';
  UPDATE judge_tasks q SET status='cancelled' FROM judgings j WHERE q.judging_id=j.id AND j.rejudging_id=batch
    AND q.status IN ('pending','running','blocked');
  IF batch_event IS NOT NULL THEN
    INSERT INTO events(id,entity_type,entity_id,op,payload)
      VALUES(batch_event,'rejudgings',batch,'update',jsonb_build_object('id',batch,'status','cancelled'));
  END IF;
  RETURN true;
END;
$$;

CREATE FUNCTION claim_judge_task(host uuid, actor uuid)
RETURNS TABLE(id uuid, judging_id uuid, lease_epoch bigint, lease_until timestamptz, kind text, testcase_id text, payload jsonb)
LANGUAGE plpgsql AS $$
DECLARE worker judgehosts%ROWTYPE;
BEGIN
  -- Separate statements inside the function give the slot count a fresh snapshot
  -- after concurrent claims for this particular host have finished.
  UPDATE judgehosts h SET last_heartbeat=clock_timestamp()
    WHERE h.id=host AND h.user_id=actor AND h.enabled RETURNING h.* INTO worker;
  IF NOT FOUND THEN RETURN; END IF;
  IF (SELECT count(*) FROM judge_tasks q WHERE q.worker_id=host
       AND q.status='running' AND q.lease_until>clock_timestamp())>=worker.parallel_slots THEN RETURN; END IF;
  RETURN QUERY
    WITH pick AS (
      SELECT q.id,j.build_artifact_key
      FROM judge_tasks q JOIN judgings j ON j.id=q.judging_id JOIN submissions s ON s.id=j.submission_id
      WHERE (q.status='pending' OR (q.status='running' AND q.lease_until<=clock_timestamp()))
        AND j.status IN ('pending','running') AND s.valid
        AND NOT EXISTS(SELECT FROM internal_errors e WHERE e.problem_id=s.problem_id AND e.scope='problem' AND NOT e.resolved)
        AND (NOT worker.restrictions ? 'contest_ids' OR worker.restrictions->'contest_ids' ? (s.contest_id::text))
        AND (NOT worker.restrictions ? 'problem_ids' OR worker.restrictions->'problem_ids' ? (s.problem_id::text))
        AND (NOT worker.restrictions ? 'language_ids' OR worker.restrictions->'language_ids' ? (s.language_id::text))
      ORDER BY j.priority DESC,(q.kind='compile') DESC,q.judging_id,q.ordinal,q.id
      FOR UPDATE OF q SKIP LOCKED LIMIT 1
    )
    UPDATE judge_tasks q SET status='running',worker_id=host,
       lease_until=clock_timestamp()+interval '60 seconds',lease_epoch=q.lease_epoch+1
    FROM pick p WHERE q.id=p.id
    RETURNING q.id,q.judging_id,q.lease_epoch,q.lease_until,q.kind,q.testcase_id,
      CASE WHEN q.kind='testcase' AND p.build_artifact_key IS NOT NULL AND q.payload->>'artifact_is_archive'='true' THEN
        jsonb_set(q.payload,'{artifact_archive_sha256}',to_jsonb(p.build_artifact_key))
      WHEN q.kind='testcase' AND p.build_artifact_key IS NOT NULL THEN
        jsonb_set(q.payload,'{files}',COALESCE(q.payload->'files','[]'::jsonb)||
          jsonb_build_array(jsonb_build_object('name','program','sha256',p.build_artifact_key,'executable',true)))
      ELSE q.payload END;
END;
$$;
