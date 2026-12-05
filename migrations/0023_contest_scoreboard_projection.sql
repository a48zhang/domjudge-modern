CREATE TABLE scoreboard_projection_leases (
    contest_id uuid PRIMARY KEY REFERENCES contests(id) ON DELETE CASCADE,
    token uuid NOT NULL,
    lease_until timestamptz NOT NULL,
    reconciled_at timestamptz,
    hint uuid,
    next_clock_at timestamptz
);

CREATE TABLE scoreboard_projection_heads (
    contest_id uuid NOT NULL REFERENCES contests(id) ON DELETE CASCADE,
    audience text NOT NULL CHECK (audience IN ('public', 'jury')),
    revision bigint NOT NULL,
    hash text NOT NULL,
    head jsonb NOT NULL,
    PRIMARY KEY (contest_id, audience)
);

CREATE TABLE scoreboard_projection_patches (
    contest_id uuid NOT NULL,
    audience text NOT NULL,
    revision bigint NOT NULL,
    base_hash text NOT NULL,
    wire text NOT NULL CHECK (octet_length(wire) <= 65536),
    published_at timestamptz NOT NULL,
    PRIMARY KEY (contest_id, audience, revision),
    FOREIGN KEY (contest_id, audience)
        REFERENCES scoreboard_projection_heads(contest_id, audience)
        ON DELETE CASCADE
);
