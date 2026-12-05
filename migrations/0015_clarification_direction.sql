-- Team questions and staff replies share team_id; preserve their direction at creation.
-- Historical messages did not record direction and remain unknown (NULL).
ALTER TABLE clarifications ADD COLUMN from_team boolean;
