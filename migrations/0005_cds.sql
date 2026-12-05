CREATE TABLE cds_positions (
    contest_id text NOT NULL,
    surface text NOT NULL,
    version bigint NOT NULL DEFAULT 0,
    PRIMARY KEY (contest_id, surface)
);
CREATE TABLE cds_events (
    id uuid PRIMARY KEY,
    tenant_id uuid,
    contest_id text NOT NULL,
    surface text NOT NULL,
    position bigint NOT NULL,
    upstream_token text,
    payload jsonb NOT NULL,
    UNIQUE (contest_id, surface, position),
    UNIQUE (contest_id, surface, upstream_token)
);
CREATE TABLE cds_entities (
    contest_id text NOT NULL,
    surface text NOT NULL,
    kind text NOT NULL,
    external_id text NOT NULL,
    body jsonb NOT NULL,
    PRIMARY KEY (contest_id, surface, kind, external_id)
);
CREATE TABLE cds_scoreboards (
    contest_id text NOT NULL,
    surface text NOT NULL,
    version uuid NOT NULL,
    body jsonb NOT NULL,
    upstream_etag text,
    PRIMARY KEY (contest_id, surface)
);
CREATE TABLE media_assets (
    id uuid PRIMARY KEY,
    tenant_id uuid,
    contest_id text NOT NULL,
    kind text NOT NULL,
    owner_ref text,
    name text NOT NULL,
    url text NOT NULL,
    public boolean NOT NULL DEFAULT false
);
CREATE INDEX media_assets_contest ON media_assets (contest_id, id);
CREATE TABLE awards (
    id uuid PRIMARY KEY,
    tenant_id uuid,
    contest_id text NOT NULL,
    external_id text NOT NULL,
    citation text NOT NULL,
    team_ids text[] NOT NULL,
    show boolean NOT NULL DEFAULT false,
    UNIQUE (contest_id, external_id)
);
CREATE TABLE commentary (
    id uuid PRIMARY KEY,
    tenant_id uuid,
    contest_id text NOT NULL,
    message text NOT NULL,
    team_ids text[] NOT NULL,
    problem_ids text[] NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    public boolean NOT NULL DEFAULT false
);
CREATE INDEX commentary_contest ON commentary (contest_id, created_at, id);
CREATE TABLE presentation_clients (
    id uuid PRIMARY KEY,
    tenant_id uuid,
    contest_id text NOT NULL,
    name text NOT NULL,
    token_hash bytea NOT NULL UNIQUE,
    sequence bigint NOT NULL DEFAULT 0,
    acknowledged bigint NOT NULL DEFAULT 0,
    seen_at timestamptz
);
CREATE TABLE presentation_commands (
    id uuid PRIMARY KEY,
    tenant_id uuid,
    client_id uuid NOT NULL REFERENCES presentation_clients(id) ON DELETE CASCADE,
    sequence bigint NOT NULL,
    body jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (client_id, sequence)
);

CREATE TABLE cds_recordings (
    id uuid PRIMARY KEY,
    tenant_id uuid,
    contest_id text NOT NULL,
    submission_id text NOT NULL,
    input_url text NOT NULL,
    status text NOT NULL DEFAULT 'queued',
    lease_epoch bigint NOT NULL DEFAULT 0,
    lease_until timestamptz,
    failure text,
    UNIQUE (contest_id, submission_id)
);
