CREATE TABLE judging_contest_settings (
  contest_id uuid PRIMARY KEY REFERENCES contests(id) ON DELETE CASCADE,
  team_sample_details boolean NOT NULL DEFAULT false
);
