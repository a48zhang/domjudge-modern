CREATE TABLE contests (
    id uuid PRIMARY KEY, tenant_id uuid, external_id text NOT NULL UNIQUE,
    name text NOT NULL, lifecycle text NOT NULL DEFAULT 'draft'
        CHECK (lifecycle IN ('draft','active','started','frozen','ended','unfrozen','inactive','finalized')),
    start_time timestamptz, start_time_enabled boolean NOT NULL DEFAULT false,
    freeze_time timestamptz, end_time timestamptz, unfreeze_time timestamptz, started_at timestamptz, frozen_at timestamptz, ended_at timestamptz, thawed_at timestamptz, finalized_at timestamptz,
    removed_intervals jsonb NOT NULL DEFAULT '[]',
    penalty_time integer NOT NULL DEFAULT 20 CHECK (penalty_time >= 0),
    scoring_mode text NOT NULL DEFAULT 'icpc' CHECK (scoring_mode IN ('icpc','ioi')),
    public boolean NOT NULL DEFAULT false
);
CREATE TABLE affiliations (
    id uuid PRIMARY KEY, tenant_id uuid, contest_id uuid NOT NULL REFERENCES contests(id),
    external_id text NOT NULL, name text NOT NULL, short_name text, country text,
    UNIQUE (contest_id, external_id)
);
CREATE TABLE team_categories (
    id uuid PRIMARY KEY, tenant_id uuid, contest_id uuid NOT NULL REFERENCES contests(id),
    external_id text NOT NULL, name text NOT NULL, color text,
    hidden boolean NOT NULL DEFAULT false, unofficial boolean NOT NULL DEFAULT false,
    UNIQUE (contest_id, external_id)
);
CREATE TABLE teams (
    id uuid PRIMARY KEY, tenant_id uuid, contest_id uuid NOT NULL REFERENCES contests(id),
    user_id uuid, category_id uuid REFERENCES team_categories(id), affiliation_id uuid REFERENCES affiliations(id),
    external_id text NOT NULL, source_id text, name text NOT NULL, location text,
    UNIQUE (contest_id, external_id)
);
CREATE INDEX teams_contest_user_idx ON teams (contest_id, user_id);
CREATE TABLE contest_problems (
    contest_id uuid NOT NULL REFERENCES contests(id), problem_id uuid NOT NULL,
    tenant_id uuid, short_name text NOT NULL, color text, points integer NOT NULL DEFAULT 1 CHECK (points >= 0),
    ordinal integer NOT NULL DEFAULT 0, lazy_eval_override boolean,
    PRIMARY KEY (contest_id, problem_id),
    UNIQUE (contest_id, short_name)
);
CREATE TABLE clarifications (
    id uuid PRIMARY KEY, tenant_id uuid, contest_id uuid NOT NULL REFERENCES contests(id),
    team_id uuid REFERENCES teams(id), problem_id uuid, reply_to_id uuid REFERENCES clarifications(id),
    author_id uuid NOT NULL, claim_user_id uuid, body text NOT NULL,
    published boolean NOT NULL DEFAULT false, created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX clarifications_contest_created_idx ON clarifications(contest_id, created_at, id);
CREATE TABLE clarification_reads (
    clarification_id uuid NOT NULL REFERENCES clarifications(id) ON DELETE CASCADE,
    user_id uuid NOT NULL, PRIMARY KEY(clarification_id, user_id)
);
CREATE TABLE balloons (
    id uuid PRIMARY KEY, tenant_id uuid, contest_id uuid NOT NULL REFERENCES contests(id),
    team_id uuid NOT NULL REFERENCES teams(id), problem_id uuid NOT NULL,
    delivered_at timestamptz, UNIQUE (contest_id, team_id, problem_id)
);
CREATE TABLE print_jobs (
    id uuid PRIMARY KEY, tenant_id uuid, contest_id uuid NOT NULL REFERENCES contests(id),
    team_id uuid NOT NULL REFERENCES teams(id), mime_type text NOT NULL, contents bytea NOT NULL,
    page_count integer NOT NULL CHECK (page_count > 0), created_at timestamptz NOT NULL DEFAULT now(),
    status text NOT NULL DEFAULT 'queued' CHECK (status IN ('queued','claimed','printed','failed'))
);
CREATE TABLE print_rate (
    contest_id uuid NOT NULL REFERENCES contests(id), team_id uuid NOT NULL REFERENCES teams(id),
    last_at timestamptz NOT NULL, PRIMARY KEY(contest_id,team_id)
);
