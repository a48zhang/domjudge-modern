CREATE TABLE problems (
    id uuid PRIMARY KEY,
    tenant_id uuid,
    external_id text NOT NULL UNIQUE,
    name text NOT NULL,
    active_version_id uuid,
    visibility text NOT NULL DEFAULT 'private' CHECK (visibility IN ('private', 'public'))
);

CREATE TABLE problem_versions (
    id uuid PRIMARY KEY,
    tenant_id uuid,
    problem_id uuid NOT NULL REFERENCES problems(id),
    manifest_hash text NOT NULL,
    limits jsonb NOT NULL,
    validation_mode text NOT NULL,
    testcases jsonb NOT NULL,
    statement_blob_key text,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (problem_id, manifest_hash),
    UNIQUE (problem_id, id)
);
ALTER TABLE problems ADD CONSTRAINT active_version_ownership
    FOREIGN KEY (id, active_version_id) REFERENCES problem_versions(problem_id, id);

CREATE TABLE executables (
    id uuid PRIMARY KEY,
    tenant_id uuid,
    name text NOT NULL,
    type text NOT NULL CHECK (type IN ('compile','run','output_validator','input_validator')),
    archive_blob_key text NOT NULL,
    sha256 text NOT NULL,
    UNIQUE (type, name, sha256)
);

CREATE TABLE languages (
    id uuid PRIMARY KEY,
    tenant_id uuid,
    name text NOT NULL UNIQUE,
    extensions text[] NOT NULL,
    entry_point_required boolean NOT NULL DEFAULT false,
    time_factor double precision NOT NULL DEFAULT 1 CHECK (time_factor > 0 AND time_factor < 'Infinity'),
    compile_exec_hash text NOT NULL,
    allow_submit boolean NOT NULL DEFAULT true,
    memory_limit_mib bigint,
    output_limit_mib bigint
);
