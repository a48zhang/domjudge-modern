-- Preserve the operator receipt switch when creating a contest from an archive.
CREATE OR REPLACE FUNCTION contest_apply_archive_setup(
    config jsonb, organizations jsonb, groups jsonb, teams jsonb, problems jsonb
) RETURNS jsonb LANGUAGE sql VOLATILE AS $$
WITH config AS (
    SELECT * FROM jsonb_to_record($1) AS v(id text, domain_id uuid,event_id uuid,name text,start_time timestamptz,
        start_time_enabled bool,end_time timestamptz,freeze_time timestamptz,unfreeze_time timestamptz,
        penalty_time int,scoring_mode text,public bool,removed_intervals jsonb,lifecycle text,history_source_contest_id text,submission_enabled bool)
), c AS (
    INSERT INTO contests(id,external_id,name,start_time,start_time_enabled,freeze_time,end_time,unfreeze_time,penalty_time,scoring_mode,public,removed_intervals,
        lifecycle,history_source_contest_id,submission_enabled)
    SELECT domain_id,id,name,start_time,start_time_enabled,freeze_time,end_time,unfreeze_time,penalty_time,scoring_mode,public,removed_intervals,
        COALESCE(lifecycle,'draft'),history_source_contest_id,COALESCE(submission_enabled,true) FROM config
    RETURNING *
), org_src AS (
    SELECT * FROM jsonb_to_recordset($2) AS v(id text,domain_id uuid,event_id uuid,name text,formal_name text,country text)
), org AS (
    INSERT INTO affiliations(id,contest_id,external_id,name,short_name,country)
    SELECT o.domain_id,c.id,o.id,COALESCE(NULLIF(o.formal_name,''),NULLIF(o.name,''),o.id),NULLIF(o.name,''),NULLIF(o.country,'') FROM org_src o CROSS JOIN c RETURNING *
), grp_src AS (
    SELECT * FROM jsonb_to_recordset($3) AS v(id text,domain_id uuid,event_id uuid,name text,color text,hidden bool,unofficial bool)
), grp AS (
    INSERT INTO team_categories(id,contest_id,external_id,name,color,hidden,unofficial)
    SELECT g.domain_id,c.id,g.id,COALESCE(g.name,g.id),g.color,COALESCE(g.hidden,false),COALESCE(g.unofficial,false) FROM grp_src g CROSS JOIN c RETURNING *
), team_src AS (
    SELECT * FROM jsonb_to_recordset($4) AS v(id text,domain_id uuid,event_id uuid,icpc_id text,name text,group_ids jsonb,organization_id text,location jsonb)
), team AS (
    INSERT INTO teams(id,contest_id,external_id,source_id,name,category_id,affiliation_id,location)
    SELECT t.domain_id,c.id,t.id,NULLIF(t.icpc_id,''),COALESCE(t.name,t.id),g.id,o.id,t.location->>'description'
    FROM team_src t CROSS JOIN c LEFT JOIN grp g ON g.external_id=t.group_ids->>0 LEFT JOIN org o ON o.external_id=t.organization_id RETURNING *
), problem_src AS (
    SELECT * FROM jsonb_to_recordset($5) AS v(id text,event_id uuid,label text,color text,rgb text,points int,ordinal int)
), mapped AS (
    SELECT s.*,p.id problem_id FROM problem_src s LEFT JOIN LATERAL (
      SELECT id FROM problems WHERE id::text=s.id OR external_id=s.id ORDER BY (id::text=s.id) DESC LIMIT 1
    ) p ON true
), cp AS (
    INSERT INTO contest_problems(contest_id,problem_id,short_name,color,points,ordinal)
    SELECT c.id,p.problem_id,p.label,COALESCE(p.rgb,p.color),COALESCE(p.points,1),COALESCE(p.ordinal,0)
    FROM mapped p CROSS JOIN c WHERE p.problem_id IS NOT NULL RETURNING *
), record_events AS (
    INSERT INTO events(id,contest_id,entity_type,entity_id,op,payload)
    SELECT config.event_id,c.id,'contests',c.id,'create',to_jsonb(c)-'tenant_id'-'history_source_contest_id' FROM c CROSS JOIN config
    UNION ALL
    SELECT s.event_id,o.contest_id,'organizations',o.id,'create',to_jsonb(o)-'tenant_id' FROM org o JOIN org_src s ON s.domain_id=o.id
    UNION ALL
    SELECT s.event_id,g.contest_id,'groups',g.id,'create',to_jsonb(g)-'tenant_id' FROM grp g JOIN grp_src s ON s.domain_id=g.id
    UNION ALL
    SELECT s.event_id,t.contest_id,'teams',t.id,'create',to_jsonb(t)-'tenant_id'-'user_id' FROM team t JOIN team_src s ON s.domain_id=t.id
    UNION ALL
    SELECT p.event_id,cp.contest_id,'problems',cp.problem_id,'create',to_jsonb(cp)-'tenant_id' FROM cp JOIN mapped p ON cp.problem_id=p.problem_id
)
SELECT jsonb_build_object('contest_id',c.id,'external_id',c.external_id,
       'organizations',(SELECT count(*) FROM org),'groups',(SELECT count(*) FROM grp),
       'teams',(SELECT count(*) FROM team),'problems',(SELECT count(*) FROM cp),
       'unlinked_problems',COALESCE((SELECT jsonb_agg(id ORDER BY id) FROM mapped WHERE problem_id IS NULL),'[]'::jsonb)) FROM c
$$;
