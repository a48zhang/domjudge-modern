-- Stable descending keyset traversal for jury-wide and contest-scoped submission pages.
CREATE INDEX submissions_created_keyset ON submissions(created_at DESC,id DESC);
CREATE INDEX submissions_contest_created_keyset ON submissions(contest_id,created_at DESC,id DESC);
