-- Empty category_scope denotes the original unfiltered audience. UUID text
-- denotes a category; unlike a UUID sentinel this cannot overlap a roster ID.
ALTER TABLE scoreboard_projection_patches
    DROP CONSTRAINT scoreboard_projection_patches_contest_id_audience_fkey,
    ADD COLUMN category_scope text NOT NULL DEFAULT '',
    DROP CONSTRAINT scoreboard_projection_patches_pkey;

ALTER TABLE scoreboard_projection_heads
    ADD COLUMN category_scope text NOT NULL DEFAULT '',
    DROP CONSTRAINT scoreboard_projection_heads_pkey,
    ADD PRIMARY KEY (contest_id, audience, category_scope);

ALTER TABLE scoreboard_projection_patches
    ADD PRIMARY KEY (contest_id, audience, category_scope, revision),
    ADD FOREIGN KEY (contest_id, audience, category_scope)
        REFERENCES scoreboard_projection_heads(contest_id, audience, category_scope)
        ON DELETE CASCADE;

CREATE TABLE scoreboard_projection_demands (
    contest_id uuid NOT NULL REFERENCES contests(id) ON DELETE CASCADE,
    audience text NOT NULL CHECK (audience IN ('public', 'jury')),
    category_id uuid NOT NULL REFERENCES team_categories(id) ON DELETE CASCADE,
    expires_at timestamptz NOT NULL,
    PRIMARY KEY (contest_id, audience, category_id)
);
CREATE INDEX scoreboard_projection_demands_active
    ON scoreboard_projection_demands(contest_id, expires_at);
