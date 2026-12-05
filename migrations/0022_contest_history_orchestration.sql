-- Keep the setup and historical domain writes in one application statement.
CREATE FUNCTION contest_apply_archive_setup(
    config jsonb, organizations jsonb, groups jsonb, teams jsonb, problems jsonb
) RETURNS jsonb LANGUAGE sql VOLATILE AS $$
WITH config AS (
    SELECT * FROM jsonb_to_record($1) AS v(id text, domain_id uuid,event_id uuid,name text,start_time timestamptz,
        start_time_enabled bool,end_time timestamptz,freeze_time timestamptz,unfreeze_time timestamptz,
        penalty_time int,scoring_mode text,public bool,removed_intervals jsonb,lifecycle text,history_source_contest_id text)
), c AS (
    INSERT INTO contests(id,external_id,name,start_time,start_time_enabled,freeze_time,end_time,unfreeze_time,penalty_time,scoring_mode,public,removed_intervals,
        lifecycle,history_source_contest_id)
    SELECT domain_id,id,name,start_time,start_time_enabled,freeze_time,end_time,unfreeze_time,penalty_time,scoring_mode,public,removed_intervals,
        COALESCE(lifecycle,'draft'),history_source_contest_id FROM config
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

CREATE FUNCTION contest_import_archive_history(
    config jsonb, organizations jsonb, groups jsonb, teams jsonb, problems jsonb,
    source text, content jsonb
) RETURNS jsonb LANGUAGE plpgsql VOLATILE AS $$
DECLARE
    setup jsonb;
    target uuid;
    team_ids jsonb;
    problem_ids jsonb;
    language_ids jsonb;
    submissions jsonb;
    judgements jsonb;
    runs jsonb;
    clarifications jsonb;
    outcome text;
BEGIN
    -- The owned setup function finishes first. The following statements can
    -- see its changes within this single caller transaction.
    setup := contest_apply_archive_setup(config, organizations, groups, teams, problems);
    target := (setup->>'contest_id')::uuid;

    SELECT COALESCE(jsonb_object_agg(t.external_id,t.id),'{}'::jsonb)
      INTO team_ids FROM teams t WHERE t.contest_id=target;
    SELECT COALESCE(jsonb_object_agg(p.external_id,p.id),'{}'::jsonb)
           || COALESCE(jsonb_object_agg(p.id::text,p.id),'{}'::jsonb)
      INTO problem_ids
      FROM contest_problems cp JOIN problems p ON p.id=cp.problem_id
      WHERE cp.contest_id=target;
    SELECT COALESCE(jsonb_object_agg(candidate.source_id,candidate.local_id),'{}'::jsonb)
      INTO language_ids FROM (
        SELECT id::text AS source_id,id AS local_id FROM languages
        UNION ALL
        SELECT entry.key,(array_agg(l.id))[1]
          FROM jsonb_each(content->'languages') entry
          JOIN languages l ON lower(l.name COLLATE "C")=lower((entry.value->>'name') COLLATE "C")
          WHERE NOT EXISTS (SELECT 1 FROM languages direct WHERE direct.id::text=entry.key)
          GROUP BY entry.key HAVING count(*)=1
      ) candidate;

    SELECT COALESCE(jsonb_agg(jsonb_build_object(
        'external_id',item.key,'team_id',team_ids->(item.value->>'team_id'),
        'problem_id',problem_ids->(item.value->>'problem_id'),
        'language_id',language_ids->(item.value->>'language_id'),
        'entry_point',item.value->'entry_point','submitted_at',item.value->'time',
        'files',content->'files'->item.key,'effective_judgement_id',content->'effective'->item.key,
        'frame',item.value)), '[]'::jsonb)
      INTO submissions FROM jsonb_each(content->'submissions') item;
    IF EXISTS (SELECT 1 FROM jsonb_array_elements(submissions) item
       WHERE item->>'team_id' IS NULL OR item->>'problem_id' IS NULL OR item->>'language_id' IS NULL) THEN
        RAISE EXCEPTION USING ERRCODE='DJ422', MESSAGE='archive_history_reference_not_mapped';
    END IF;

    SELECT COALESCE(jsonb_agg(jsonb_build_object(
        'external_id',item.key,'submission_id',item.value->'submission_id',
        'verdict',item.value->'judgement_type_id','started_at',item.value->'start_time',
        'finished_at',item.value->'end_time','score',item.value->'score','frame',item.value)), '[]'::jsonb)
      INTO judgements FROM jsonb_each(content->'judgements') item;
    SELECT COALESCE(jsonb_agg(jsonb_build_object(
        'external_id',item.key,'judgement_id',item.value->'judgement_id','ordinal',item.value->'ordinal',
        'verdict',item.value->'judgement_type_id','run_time',item.value->'run_time',
        'finished_at',item.value->'time','frame',item.value)), '[]'::jsonb)
      INTO runs FROM jsonb_each(content->'runs') item;

    SELECT COALESCE(jsonb_agg(jsonb_build_object(
        'id',item.key,'from_team_id',team_ids->(item.value->>'from_team_id'),
        'to_team_id',team_ids->(item.value->>'to_team_id'),
        'reply_external_id',item.value->'reply_to_id','problem_id',problem_ids->(item.value->>'problem_id'),
        'text',item.value->'text','occurred_at',item.value->'time','contest_time',item.value->'contest_time',
        'frame',item.value)), '[]'::jsonb)
      INTO clarifications FROM jsonb_each(content->'clarifications') item;
    IF EXISTS (
        SELECT 1 FROM jsonb_array_elements(clarifications) item
        WHERE (item->'frame'->>'from_team_id' IS NOT NULL AND item->>'from_team_id' IS NULL)
           OR (item->'frame'->>'to_team_id' IS NOT NULL AND item->>'to_team_id' IS NULL)
           OR (item->'frame'->>'problem_id' IS NOT NULL AND item->>'problem_id' IS NULL)
    ) THEN
        RAISE EXCEPTION USING ERRCODE='DJ422', MESSAGE='archive_history_reference_not_mapped';
    END IF;

    IF EXISTS (SELECT 1 FROM jsonb_array_elements(clarifications) item
       WHERE item->>'from_team_id' IS NOT NULL AND item->>'to_team_id' IS NOT NULL) THEN
        RAISE EXCEPTION USING ERRCODE='DJ422', MESSAGE='invalid_archive_clarification_direction';
    END IF;

    outcome := import_judging_archive_history(target, source, jsonb_build_object(
        'submissions',submissions,'judgements',judgements,'runs',runs));
    IF outcome = 'unknown_team_mapping' THEN
        RAISE EXCEPTION USING ERRCODE='DJ422', MESSAGE='archive_history_reference_not_mapped';
    ELSIF outcome IS DISTINCT FROM 'ok' THEN
        RAISE EXCEPTION USING ERRCODE='DJ409', MESSAGE='archive_history_identity_conflict';
    END IF;
    outcome := contest_apply_archive_clarifications(target, source, clarifications);
    IF outcome IS DISTINCT FROM 'ok' THEN
        RAISE EXCEPTION USING ERRCODE='DJ409', MESSAGE='archive_history_identity_conflict';
    END IF;
    RETURN setup;
END;
$$;
