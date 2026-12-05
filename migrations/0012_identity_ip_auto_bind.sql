ALTER TABLE identity_settings ADD COLUMN ip_auto_bind boolean NOT NULL DEFAULT false;

CREATE TABLE identity_ip_bindings (
    user_id uuid PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    tenant_id uuid,
    address inet NOT NULL UNIQUE
);
