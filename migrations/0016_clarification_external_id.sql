ALTER TABLE clarifications ADD COLUMN external_id text;
-- The canonical ID is opaque and contest-scoped; existing UUIDs stay valid.
CREATE UNIQUE INDEX clarifications_canonical_id ON clarifications (
    contest_id, (COALESCE(external_id, id::text))
);
