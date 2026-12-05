CREATE TABLE submission_rate (
  contest_id uuid NOT NULL REFERENCES contests(id) ON DELETE CASCADE,
  team_id uuid NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
  accepted_at timestamptz NOT NULL,
  PRIMARY KEY (contest_id, team_id)
);
