-- Synthetic completed fixture for the external contest tools. Use an empty migrated DB.
INSERT INTO users(id,username,password_hash,roles) VALUES
 ('10000000-0000-7000-8000-000000000001','icpc-fixture-team','fixture',ARRAY['team']);
INSERT INTO contests(id,external_id,name,lifecycle,public,start_time,start_time_enabled,
 freeze_time,end_time,unfreeze_time,started_at,frozen_at,ended_at,thawed_at,finalized_at)
 VALUES('10000000-0000-7000-8000-000000000002','icpc-fixture','ICPC interoperability fixture','finalized',true,
 '2026-01-01 12:00+00',true,'2026-01-01 15:00+00','2026-01-01 16:00+00','2026-01-01 16:10+00',
 '2026-01-01 12:00+00','2026-01-01 15:00+00','2026-01-01 16:00+00','2026-01-01 16:10+00','2026-01-01 16:11+00');
INSERT INTO team_categories(id,contest_id,external_id,name)
 VALUES('10000000-0000-7000-8000-000000000003','10000000-0000-7000-8000-000000000002','students','Students');
INSERT INTO teams(id,contest_id,user_id,category_id,external_id,name)
 VALUES('10000000-0000-7000-8000-000000000004','10000000-0000-7000-8000-000000000002',
 '10000000-0000-7000-8000-000000000001','10000000-0000-7000-8000-000000000003','team-1','Fixture Team');
INSERT INTO problems(id,external_id,name,visibility)
 VALUES('10000000-0000-7000-8000-000000000005','hello','Hello','public');
INSERT INTO problem_versions(id,problem_id,manifest_hash,limits,validation_mode,testcases)
 VALUES('10000000-0000-7000-8000-000000000006','10000000-0000-7000-8000-000000000005',
 'fixture','{"time_limit":1}','default','[{"id":"data/secret/01"}]');
UPDATE problems SET active_version_id='10000000-0000-7000-8000-000000000006' WHERE external_id='hello';
INSERT INTO contest_problems(contest_id,problem_id,short_name,color)
 VALUES('10000000-0000-7000-8000-000000000002','10000000-0000-7000-8000-000000000005','A','red');
INSERT INTO languages(id,name,extensions,compile_exec_hash)
 VALUES('10000000-0000-7000-8000-000000000007','C++',ARRAY['cpp'],'fixture');
INSERT INTO submissions(id,contest_id,problem_id,problem_version_id,team_id,user_id,language_id,files_manifest,created_at)
 VALUES('10000000-0000-7000-8000-000000000008','10000000-0000-7000-8000-000000000002',
 '10000000-0000-7000-8000-000000000005','10000000-0000-7000-8000-000000000006',
 '10000000-0000-7000-8000-000000000004','10000000-0000-7000-8000-000000000001',
 '10000000-0000-7000-8000-000000000007','[]','2026-01-01 12:42+00');
INSERT INTO judgings(id,submission_id,status,verdict,finished_at)
 VALUES('10000000-0000-7000-8000-000000000009','10000000-0000-7000-8000-000000000008',
 'done','AC','2026-01-01 12:42:03+00');
UPDATE submissions SET active_judging_id='10000000-0000-7000-8000-000000000009' WHERE id='10000000-0000-7000-8000-000000000008';
INSERT INTO judge_tasks(id,judging_id,kind,testcase_id,ordinal,status,payload,first_claim_at)
 VALUES
 ('10000000-0000-7000-8000-000000000010','10000000-0000-7000-8000-000000000009','compile',NULL,0,'done','{}','2026-01-01 12:42:01+00'),
 ('10000000-0000-7000-8000-000000000011','10000000-0000-7000-8000-000000000009','testcase','data/secret/01',1,'done','{}','2026-01-01 12:42:02+00');
INSERT INTO runs(id,task_id,judging_id,testcase_id,verdict,cpu_time_ms,wall_time_ms,mem_kb,finished_at)
 VALUES('10000000-0000-7000-8000-000000000012','10000000-0000-7000-8000-000000000011','10000000-0000-7000-8000-000000000009',
 'data/secret/01','AC',40,48,1024,'2026-01-01 12:42:02.048+00');
