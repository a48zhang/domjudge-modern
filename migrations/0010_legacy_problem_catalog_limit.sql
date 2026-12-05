-- Legacy problems.yaml may specify the limit before BAPCtools uploads its ZIP.
ALTER TABLE problems ADD COLUMN catalog_time_limit double precision;
