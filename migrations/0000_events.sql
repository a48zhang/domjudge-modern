CREATE TABLE events (
  id uuid PRIMARY KEY,
  contest_id uuid,
  entity_type text NOT NULL,
  entity_id uuid NOT NULL,
  op text NOT NULL,
  payload jsonb NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX events_contest_id_idx ON events(contest_id,id);
