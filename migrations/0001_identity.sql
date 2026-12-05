CREATE TABLE users (
    id uuid PRIMARY KEY,
    tenant_id uuid,
    username text NOT NULL UNIQUE,
    password_hash text NOT NULL,
    roles text[] NOT NULL,
    enabled boolean NOT NULL DEFAULT true,
    ip_allowlist text[] NOT NULL DEFAULT '{}'
);

CREATE TABLE api_tokens (
    id uuid PRIMARY KEY,
    tenant_id uuid,
    user_id uuid NOT NULL REFERENCES users(id),
    token_hash bytea NOT NULL UNIQUE,
    scopes text[] NOT NULL,
    expires_at timestamptz
);

CREATE TABLE audit_logs (
    id uuid PRIMARY KEY,
    tenant_id uuid,
    actor_id uuid REFERENCES users(id),
    action text NOT NULL,
    target_id uuid,
    payload jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE identity_settings (
    singleton boolean PRIMARY KEY CHECK (singleton),
    tenant_id uuid,
    self_registration boolean NOT NULL DEFAULT false,
    self_password_change boolean NOT NULL DEFAULT true,
    ip_binding boolean NOT NULL DEFAULT false,
    bootstrapped boolean NOT NULL DEFAULT false
);
INSERT INTO identity_settings (singleton) VALUES (true);
