ALTER TABLE scoreboard_projection_heads
    DROP CONSTRAINT scoreboard_projection_heads_audience_check,
    ADD CHECK (audience IN ('public', 'jury') OR (audience = 'team' AND category_scope = ''));

CREATE TABLE scoreboard_projection_team_demands (
    contest_id uuid NOT NULL REFERENCES contests(id) ON DELETE CASCADE,
    team_id uuid NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
    generation uuid NOT NULL,
    expires_at timestamptz NOT NULL,
    PRIMARY KEY (contest_id, team_id)
);
CREATE INDEX scoreboard_projection_team_demands_active
    ON scoreboard_projection_team_demands(contest_id, expires_at);

CREATE TABLE scoreboard_projection_team_overlays (
    contest_id uuid NOT NULL,
    team_id uuid NOT NULL,
    generation uuid NOT NULL,
    baseline_hash text NOT NULL,
    hash text NOT NULL,
    descriptor jsonb NOT NULL,
    PRIMARY KEY (contest_id, team_id),
    FOREIGN KEY (contest_id, team_id)
        REFERENCES scoreboard_projection_team_demands(contest_id, team_id) ON DELETE CASCADE
);
