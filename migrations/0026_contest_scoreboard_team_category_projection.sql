ALTER TABLE scoreboard_projection_heads
    DROP CONSTRAINT scoreboard_projection_heads_check,
    ADD CHECK (audience IN ('public', 'jury', 'team'));

ALTER TABLE scoreboard_projection_team_overlays
    DROP CONSTRAINT scoreboard_projection_team_overlays_contest_id_team_id_fkey,
    DROP CONSTRAINT scoreboard_projection_team_overlays_pkey,
    ADD COLUMN category_scope text NOT NULL DEFAULT '',
    ADD PRIMARY KEY (contest_id, category_scope, team_id);

ALTER TABLE scoreboard_projection_team_demands
    DROP CONSTRAINT scoreboard_projection_team_demands_pkey,
    ADD COLUMN category_scope text NOT NULL DEFAULT '',
    ADD COLUMN category_id uuid GENERATED ALWAYS AS (NULLIF(category_scope, '')::uuid) STORED
        REFERENCES team_categories(id) ON DELETE CASCADE,
    ADD PRIMARY KEY (contest_id, category_scope, team_id);

ALTER TABLE scoreboard_projection_team_overlays
    ADD FOREIGN KEY (contest_id, category_scope, team_id)
        REFERENCES scoreboard_projection_team_demands(contest_id, category_scope, team_id) ON DELETE CASCADE;
