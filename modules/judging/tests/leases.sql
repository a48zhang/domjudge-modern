-- Run against an empty database migrated through 0004, using psql -v ON_ERROR_STOP=1.
BEGIN;
INSERT INTO users(id,username,password_hash,roles) VALUES
  ('10000000-0000-7000-8000-000000000001','host-a','fixture',ARRAY['judgehost']),
  ('10000000-0000-7000-8000-000000000002','host-b','fixture',ARRAY['judgehost']),
  ('10000000-0000-7000-8000-000000000003','team','fixture',ARRAY['team']);
INSERT INTO judgehosts(id,user_id,hostname) VALUES
  ('20000000-0000-7000-8000-000000000001','10000000-0000-7000-8000-000000000001','host-a'),
  ('20000000-0000-7000-8000-000000000002','10000000-0000-7000-8000-000000000002','host-b');
INSERT INTO problems(id,external_id,name) VALUES('30000000-0000-7000-8000-000000000001','p','Fixture');
INSERT INTO problem_versions(id,problem_id,manifest_hash,limits,validation_mode,testcases)
 VALUES('30000000-0000-7000-8000-000000000002','30000000-0000-7000-8000-000000000001','fixture','{}','default','[]');
INSERT INTO languages(id,name,extensions,compile_exec_hash)
 VALUES('30000000-0000-7000-8000-000000000003','C++',ARRAY['cpp'],'fixture');
INSERT INTO submissions(id,problem_id,problem_version_id,language_id,team_id,user_id,files_manifest)
 VALUES('40000000-0000-7000-8000-000000000001','30000000-0000-7000-8000-000000000001',
 '30000000-0000-7000-8000-000000000002','30000000-0000-7000-8000-000000000003',
 '10000000-0000-7000-8000-000000000003','10000000-0000-7000-8000-000000000003','[]');
INSERT INTO judgings(id,submission_id) VALUES('40000000-0000-7000-8000-000000000002','40000000-0000-7000-8000-000000000001');
UPDATE submissions SET active_judging_id='40000000-0000-7000-8000-000000000002';
INSERT INTO judge_tasks(id,judging_id,kind,testcase_id,ordinal,status,payload,worker_id,lease_until,lease_epoch) VALUES
 ('50000000-0000-7000-8000-000000000001','40000000-0000-7000-8000-000000000002','compile',NULL,0,'running','{}',
  '20000000-0000-7000-8000-000000000001',clock_timestamp()+interval '1 minute',1),
 ('50000000-0000-7000-8000-000000000002','40000000-0000-7000-8000-000000000002','testcase','1',1,'blocked','{}',NULL,NULL,0),
 ('50000000-0000-7000-8000-000000000003','40000000-0000-7000-8000-000000000002','testcase','2',2,'blocked','{}',NULL,NULL,0);
DO $$
DECLARE
  host_a constant uuid := '20000000-0000-7000-8000-000000000001';
  host_b constant uuid := '20000000-0000-7000-8000-000000000002';
  actor_a constant uuid := '10000000-0000-7000-8000-000000000001';
  actor_b constant uuid := '10000000-0000-7000-8000-000000000002';
  original constant uuid := '40000000-0000-7000-8000-000000000002';
  sid constant uuid := '40000000-0000-7000-8000-000000000001';
  c1 constant uuid := '50000000-0000-7000-8000-000000000002';
  c2 constant uuid := '50000000-0000-7000-8000-000000000003';
  run_1 constant uuid := '60000000-0000-7000-8000-000000000001';
  run_2 constant uuid := '60000000-0000-7000-8000-000000000002';
  ev constant uuid := '60000000-0000-7000-8000-000000000003';
  candidate constant uuid := '70000000-0000-7000-8000-000000000001';
  batch1 constant uuid := '70000000-0000-7000-8000-000000000010';
  batch2 constant uuid := '70000000-0000-7000-8000-000000000020';
  ev2 constant uuid := '60000000-0000-7000-8000-000000000004';
BEGIN
  IF complete_judge_task('50000000-0000-7000-8000-000000000001',host_a,actor_a,1,'{"verdict":"AC"}',run_1,ev)<>'accepted' THEN
    RAISE EXCEPTION 'compile was rejected';
  END IF;
  IF (SELECT count(*) FROM judge_tasks WHERE judging_id=original AND status='pending')<>2 THEN
    RAISE EXCEPTION 'parallel evaluation did not open both tasks';
  END IF;
  IF NOT EXISTS (SELECT FROM claim_judge_task(host_a,actor_a) WHERE id=c1 AND lease_epoch=1)
    THEN RAISE EXCEPTION 'first runner did not claim first test task'; END IF;
  IF EXISTS (SELECT FROM claim_judge_task(host_a,actor_a))
    THEN RAISE EXCEPTION 'worker exceeded configured slots'; END IF;
  IF NOT EXISTS (SELECT FROM claim_judge_task(host_b,actor_b) WHERE id=c2 AND lease_epoch=1)
    THEN RAISE EXCEPTION 'second runner did not claim distinct test task'; END IF;
  IF complete_judge_task(c2,host_b,actor_b,1,'{"verdict":"AC"}',run_2,ev)<>'accepted' THEN RAISE EXCEPTION 'second host result rejected'; END IF;
  UPDATE judge_tasks SET lease_until=clock_timestamp()-interval '1 second' WHERE id=c1;
  IF NOT EXISTS (SELECT FROM claim_judge_task(host_b,actor_b) WHERE id=c1 AND lease_epoch=2)
    THEN RAISE EXCEPTION 'expired task not reassigned'; END IF;
  IF complete_judge_task(c1,host_a,actor_a,1,'{"verdict":"WA"}',run_1,ev)<>'stale' THEN RAISE EXCEPTION 'stale lease accepted'; END IF;
  IF (SELECT status FROM judgings WHERE id=original)='done' THEN RAISE EXCEPTION 'judgment completed before both tasks'; END IF;
  IF complete_judge_task(c1,host_b,actor_b,2,'{"verdict":"WA"}',run_1,ev)<>'accepted' THEN RAISE EXCEPTION 'current lease rejected'; END IF;
  IF complete_judge_task(c1,host_b,actor_b,2,'{"verdict":"WA"}',run_1,ev)<>'duplicate' THEN RAISE EXCEPTION 'current retry is not idempotent'; END IF;
  IF (SELECT verdict FROM judgings WHERE id=original)<>'WA' OR (SELECT count(*) FROM runs WHERE judging_id=original)<>2 THEN
    RAISE EXCEPTION 'unexpected aggregate';
  END IF;
  INSERT INTO rejudgings(id,reason) VALUES(batch1,'cancel fixture'),(batch2,'apply fixture');
  INSERT INTO judgings(id,submission_id,rejudging_id,status,verdict) VALUES(candidate,sid,batch1,'done','AC');
  IF NOT cancel_judging_batch(batch1) OR (SELECT active_judging_id FROM submissions WHERE id=sid)<>original THEN
    RAISE EXCEPTION 'cancel altered effective judgment';
  END IF;
  UPDATE judgings SET rejudging_id=batch2,status='running' WHERE id=candidate;
  IF apply_judging_batch(batch2,jsonb_build_object(sid::text,ev2)) THEN RAISE EXCEPTION 'incomplete batch applied'; END IF;
  UPDATE judgings SET status='done' WHERE id=candidate;
  IF NOT apply_judging_batch(batch2,jsonb_build_object(sid::text,ev2)) THEN RAISE EXCEPTION 'completed batch did not apply'; END IF;
  IF (SELECT active_judging_id FROM submissions WHERE id=sid)<>candidate THEN RAISE EXCEPTION 'apply did not publish candidate'; END IF;
END;
$$;
DO $$
DECLARE
  jid constant uuid := '70000000-0000-7000-8000-000000000031';
  ca constant uuid := '70000000-0000-7000-8000-000000000032';
  cb constant uuid := '70000000-0000-7000-8000-000000000033';
  cc constant uuid := '70000000-0000-7000-8000-000000000034';
  host_a constant uuid := '20000000-0000-7000-8000-000000000001';
  actor_a constant uuid := '10000000-0000-7000-8000-000000000001';
  validator jsonb := '{
    "data/secret":{"max":100,"aggregation":"sum","mode":"none","requires":[]},
    "data/secret/a":{"max":30,"aggregation":"pass-fail","mode":"none","requires":[]},
    "data/secret/b":{"max":20,"aggregation":"pass-fail","mode":"none","requires":[]},
    "data/secret/c":{"max":50,"aggregation":"pass-fail","mode":"none","requires":["data/secret/b"]}
  }';
BEGIN
  INSERT INTO judgings(id,submission_id,score_config)
  VALUES(jid,'40000000-0000-7000-8000-000000000001',validator);
  INSERT INTO judge_tasks(id,judging_id,kind,testcase_id,ordinal,status,payload)
  VALUES(ca,jid,'testcase','a',1,'blocked','{"group":"data/secret/a"}'),
        (cb,jid,'testcase','b',2,'blocked','{"group":"data/secret/b"}'),
        (cc,jid,'testcase','c',3,'blocked','{"group":"data/secret/c"}');
  PERFORM open_scoring_tasks(jid,validator);
  IF (SELECT status FROM judge_tasks WHERE id=cc)<>'blocked' THEN RAISE EXCEPTION 'dependency not respected'; END IF;
  IF NOT EXISTS (SELECT FROM claim_judge_task(host_a,actor_a) WHERE id=ca) THEN RAISE EXCEPTION 'expected group a'; END IF;
  PERFORM complete_judge_task(ca,host_a,actor_a,1,'{"verdict":"AC"}','60000000-0000-7000-8000-000000000005','60000000-0000-7000-8000-000000000006');
  IF NOT EXISTS (SELECT FROM claim_judge_task(host_a,actor_a) WHERE id=cb) THEN RAISE EXCEPTION 'expected group b'; END IF;
  PERFORM complete_judge_task(cb,host_a,actor_a,1,'{"verdict":"WA"}','60000000-0000-7000-8000-000000000007','60000000-0000-7000-8000-000000000008');
  IF NOT EXISTS(SELECT FROM judgings WHERE id=jid AND status='done' AND score=30)
     OR (SELECT status FROM judge_tasks WHERE id=cc)<>'skipped' THEN
    RAISE EXCEPTION 'IOI subtask aggregation/dependency failed';
  END IF;
END;
$$;
ROLLBACK;
