-- Fixture uses a private candidate and real task result recording.
BEGIN;
INSERT INTO users(id,username,password_hash,roles) VALUES
 ('96000000-0000-7000-8000-000000000001','ccs-runner','fixture',ARRAY['judgehost']),
 ('96000000-0000-7000-8000-000000000002','ccs-team','fixture',ARRAY['team']);
INSERT INTO judgehosts(id,user_id,hostname,restrictions) VALUES
 ('96000000-0000-7000-8000-000000000003','96000000-0000-7000-8000-000000000001','ccs-runner',
  '{"contest_ids":["96000000-0000-7000-8000-000000000004"]}');
INSERT INTO contests(id,external_id,name,lifecycle,public,start_time,freeze_time) VALUES
 ('96000000-0000-7000-8000-000000000004','ccs-run-fixture','Run Fixture','frozen',true,now()-interval '3 hours',now()-interval '1 hour');
INSERT INTO team_categories(id,contest_id,external_id,name,hidden) VALUES
 ('96000000-0000-7000-8000-00000000000f','96000000-0000-7000-8000-000000000004','hidden','Hidden',true);
INSERT INTO teams(id,contest_id,user_id,category_id,external_id,name) VALUES
 ('96000000-0000-7000-8000-000000000005','96000000-0000-7000-8000-000000000004','96000000-0000-7000-8000-000000000002',NULL,'regular','Regular'),
 ('96000000-0000-7000-8000-00000000000e','96000000-0000-7000-8000-000000000004',NULL,'96000000-0000-7000-8000-00000000000f','hidden','Hidden');
INSERT INTO problems(id,external_id,name) VALUES('96000000-0000-7000-8000-000000000006','ccs-run-problem','Fixture');
INSERT INTO problem_versions(id,problem_id,manifest_hash,limits,validation_mode,testcases)
 VALUES ('96000000-0000-7000-8000-000000000007','96000000-0000-7000-8000-000000000006','ccs-fixture','{}','default','[{}]');
INSERT INTO languages(id,name,extensions,compile_exec_hash) VALUES('96000000-0000-7000-8000-000000000008','CCS C++',ARRAY['cpp'],'fixture');
INSERT INTO contest_problems(contest_id,problem_id,short_name)
 VALUES('96000000-0000-7000-8000-000000000004','96000000-0000-7000-8000-000000000006','A');
INSERT INTO submissions(id,contest_id,problem_id,problem_version_id,team_id,user_id,language_id,files_manifest,created_at)
 SELECT v.id::uuid,'96000000-0000-7000-8000-000000000004','96000000-0000-7000-8000-000000000006',
  '96000000-0000-7000-8000-000000000007',v.team::uuid,'96000000-0000-7000-8000-000000000002',
  '96000000-0000-7000-8000-000000000008','[]',now()-v.elapsed::interval
 FROM (VALUES
   ('96000000-0000-7000-8000-000000000009','96000000-0000-7000-8000-000000000005','2 hours'),
   ('96000000-0000-7000-8000-00000000000a','96000000-0000-7000-8000-000000000005','30 minutes'),
   ('96000000-0000-7000-8000-00000000000b','96000000-0000-7000-8000-00000000000e','2 hours')
 ) v(id,team,elapsed);
INSERT INTO judgings(id,submission_id)
 VALUES
 ('96000000-0000-7000-8000-000000000010','96000000-0000-7000-8000-000000000009'),
 ('96000000-0000-7000-8000-000000000011','96000000-0000-7000-8000-00000000000a'),
 ('96000000-0000-7000-8000-000000000012','96000000-0000-7000-8000-00000000000b');
UPDATE submissions s SET active_judging_id=j.id FROM judgings j WHERE j.submission_id=s.id;
WITH owned AS (
 SELECT id,submission_id FROM judgings WHERE id IN (
   '96000000-0000-7000-8000-000000000010','96000000-0000-7000-8000-000000000011','96000000-0000-7000-8000-000000000012')
)
INSERT INTO judge_tasks(id,judging_id,kind,testcase_id,ordinal,status,payload)
 SELECT v.id::uuid,j.id,'testcase','case-1',1,v.status,'{}'
 FROM (VALUES
   ('96000000-0000-7000-8000-000000000020','96000000-0000-7000-8000-000000000010','blocked'),
   ('96000000-0000-7000-8000-000000000021','96000000-0000-7000-8000-000000000011','done'),
   ('96000000-0000-7000-8000-000000000022','96000000-0000-7000-8000-000000000012','done')
 ) v(id,judging,status) JOIN owned j ON j.id=v.judging::uuid;
INSERT INTO judge_tasks(id,judging_id,kind,ordinal,status,payload) VALUES
 ('96000000-0000-7000-8000-000000000023','96000000-0000-7000-8000-000000000010','compile',0,'pending','{}');
INSERT INTO runs(id,task_id,judging_id,testcase_id,verdict,cpu_time_ms,finished_at)
 VALUES
  ('96000000-0000-7000-8000-000000000031','96000000-0000-7000-8000-000000000021','96000000-0000-7000-8000-000000000011','case-1','WA',79,now()),
  ('96000000-0000-7000-8000-000000000032','96000000-0000-7000-8000-000000000022','96000000-0000-7000-8000-000000000012','case-1','AC',135,now());

DO $$
DECLARE
 host constant uuid:='96000000-0000-7000-8000-000000000003';
 actor constant uuid:='96000000-0000-7000-8000-000000000001';
 old_j constant uuid:='96000000-0000-7000-8000-000000000010';
 cid constant uuid:='96000000-0000-7000-8000-000000000004';
 sid constant uuid:='96000000-0000-7000-8000-000000000009';
 compile constant uuid:='96000000-0000-7000-8000-000000000023';
 testcase constant uuid:='96000000-0000-7000-8000-000000000020';
 run_id constant uuid:='96000000-0000-7000-8000-000000000030';
 batch constant uuid:='96000000-0000-7000-8000-000000000041';
 candidate_j constant uuid:='96000000-0000-7000-8000-000000000042';
 candidate_run constant uuid:='96000000-0000-7000-8000-000000000043';
 publish_run constant uuid:='96000000-0000-7000-8000-000000000046';
 first_clock timestamptz;
BEGIN
 IF NOT EXISTS(SELECT FROM claim_judge_task_with_start(host,actor,'96000000-0000-7000-8000-000000000027') q WHERE q.id=compile)
    THEN RAISE EXCEPTION 'expected compile claim'; END IF;
 SELECT q.first_claim_at INTO first_clock FROM judge_tasks q WHERE q.id=compile;
 IF first_clock IS NULL OR NOT EXISTS(SELECT FROM events WHERE contest_id=cid AND entity_type='judgings' AND entity_id=old_j AND op='create')
    THEN RAISE EXCEPTION 'effective judgement start must be recorded'; END IF;
 UPDATE judge_tasks SET lease_until=clock_timestamp()-interval '1 second' WHERE id=compile;
 PERFORM claim_judge_task_with_start(host,actor,'96000000-0000-7000-8000-000000000028');
 IF first_clock IS DISTINCT FROM (SELECT q.first_claim_at FROM judge_tasks q WHERE q.id=compile)
    THEN RAISE EXCEPTION 'retry changed original claim time'; END IF;
 PERFORM complete_judge_task(compile,host,actor,2,'{"verdict":"AC"}',run_id,'96000000-0000-7000-8000-000000000029');
 IF NOT EXISTS(SELECT FROM claim_judge_task_with_start(host,actor,'96000000-0000-7000-8000-00000000002a') q WHERE q.id=testcase)
    THEN RAISE EXCEPTION 'expected testcase claim'; END IF;
 PERFORM complete_judge_task(testcase,host,actor,1,'{"verdict":"WA","cpu_time_ms":123}',run_id,'96000000-0000-7000-8000-00000000002b');
 IF NOT EXISTS(SELECT FROM runs WHERE id=run_id AND finished_at>=first_clock)
    OR NOT EXISTS(SELECT FROM events WHERE contest_id=cid AND entity_type='runs' AND entity_id=run_id)
    THEN RAISE EXCEPTION 'effective testcase timing or event missing'; END IF;

 INSERT INTO rejudgings(id,reason) VALUES(batch,'Publish candidate');
 INSERT INTO judgings(id,submission_id,rejudging_id,status,verdict) VALUES(candidate_j,sid,batch,'done','AC');
 INSERT INTO judge_tasks(id,judging_id,kind,testcase_id,ordinal,status,payload) VALUES
  ('96000000-0000-7000-8000-000000000044',candidate_j,'testcase','case-1',1,'done','{}');
 INSERT INTO runs(id,task_id,judging_id,testcase_id,verdict,cpu_time_ms)
  VALUES(candidate_run,'96000000-0000-7000-8000-000000000044',candidate_j,'case-1','AC',62);
 IF EXISTS(SELECT FROM events WHERE entity_type='runs' AND entity_id=candidate_run)
    THEN RAISE EXCEPTION 'candidate result leaked into CCS'; END IF;
 IF NOT apply_judging_batch_with_runs(batch,
    jsonb_build_object(sid::text,'96000000-0000-7000-8000-000000000045'),
    '96000000-0000-7000-8000-000000000047',jsonb_build_object(candidate_run::text,publish_run::text),
    jsonb_build_object(run_id::text,'96000000-0000-7000-8000-00000000004a'))
    THEN RAISE EXCEPTION 'candidate apply failed'; END IF;
 IF NOT EXISTS(SELECT FROM events WHERE id=publish_run AND entity_type='runs' AND entity_id=candidate_run)
    THEN RAISE EXCEPTION 'application did not append a fresh run event'; END IF;
 IF NOT EXISTS(SELECT FROM events WHERE entity_type='runs' AND entity_id=run_id AND op='delete')
    THEN RAISE EXCEPTION 'application did not retire superseded run'; END IF;
END;
$$;
ROLLBACK;
