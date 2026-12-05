CREATE TABLE contest_archive_clarifications (
    contest_id uuid NOT NULL REFERENCES contests(id),
    source_contest_id text NOT NULL,
    external_id text NOT NULL,
    from_team_id uuid REFERENCES teams(id),
    to_team_id uuid REFERENCES teams(id),
    reply_external_id text,
    problem_id uuid,
    text text NOT NULL,
    occurred_at timestamptz NOT NULL,
    contest_time text,
    frame jsonb NOT NULL,
    PRIMARY KEY (contest_id, source_contest_id, external_id),
    FOREIGN KEY (contest_id, problem_id) REFERENCES contest_problems(contest_id, problem_id),
    CHECK (from_team_id IS NULL OR to_team_id IS NULL)
);
