-- Apply after ../icpc-fixture.sql. The second solve occurs during the freeze
-- and must create an explicit judging step in the visual Resolver.
INSERT INTO users(id,username,password_hash,roles) VALUES
 ('10000000-0000-7000-8000-000000000021','icpc-fixture-frozen-team','fixture',ARRAY['team']);
INSERT INTO teams(id,contest_id,user_id,category_id,external_id,name)
 VALUES('10000000-0000-7000-8000-000000000022','10000000-0000-7000-8000-000000000002',
 '10000000-0000-7000-8000-000000000021','10000000-0000-7000-8000-000000000003','team-freeze','Frozen Fixture Team');
INSERT INTO submissions(id,contest_id,problem_id,problem_version_id,team_id,user_id,language_id,files_manifest,created_at)
 VALUES('10000000-0000-7000-8000-000000000023','10000000-0000-7000-8000-000000000002',
 '10000000-0000-7000-8000-000000000005','10000000-0000-7000-8000-000000000006',
 '10000000-0000-7000-8000-000000000022','10000000-0000-7000-8000-000000000021',
 '10000000-0000-7000-8000-000000000007','[]','2026-01-01 15:25+00');
INSERT INTO judgings(id,submission_id,status,verdict,finished_at)
 VALUES('10000000-0000-7000-8000-000000000024','10000000-0000-7000-8000-000000000023',
 'done','AC','2026-01-01 15:25:03+00');
UPDATE submissions SET active_judging_id='10000000-0000-7000-8000-000000000024'
 WHERE id='10000000-0000-7000-8000-000000000023';
-- Resolver 2.5.1082's default World Finals medal template assigns four
-- gold and four silver before bronze. Keep a full twelve-team medal slate
-- so the native Ranking does not try to read its missing bronze index.
INSERT INTO teams(id,contest_id,category_id,external_id,name)
 SELECT ('10000000-0000-7000-8000-'||lpad(n::text,12,'0'))::uuid,
 '10000000-0000-7000-8000-000000000002','10000000-0000-7000-8000-000000000003',
 'filler-'||n,'Fixture Team '||n FROM generate_series(30,39) n;
