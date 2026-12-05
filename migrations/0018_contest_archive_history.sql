-- An imported historical contest uses one source projection rather than live submissions.
ALTER TABLE contests ADD COLUMN history_source_contest_id text;
