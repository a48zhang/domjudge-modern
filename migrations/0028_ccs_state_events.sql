-- Each CCS state milestone is published once per contest, with a resumable token.
CREATE UNIQUE INDEX events_ccs_state_milestone_idx ON events(contest_id, op)
    WHERE entity_type = 'state';
