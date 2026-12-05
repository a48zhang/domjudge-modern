-- Imported CCS outcomes are history, never local submissions or judge work.
CREATE TABLE judging_history_submissions (
    contest_id uuid NOT NULL REFERENCES contests(id),
    source_contest_id text NOT NULL,
    external_id text NOT NULL,
    team_id uuid NOT NULL REFERENCES teams(id),
    problem_id uuid NOT NULL,
    language_id uuid NOT NULL REFERENCES languages(id),
    entry_point text,
    submitted_at timestamptz NOT NULL,
    files jsonb,
    effective_judgement_id text,
    frame jsonb NOT NULL,
    PRIMARY KEY (contest_id, source_contest_id, external_id),
    FOREIGN KEY (contest_id, problem_id) REFERENCES contest_problems(contest_id, problem_id)
);

CREATE TABLE judging_history_judgements (
    contest_id uuid NOT NULL,
    source_contest_id text NOT NULL,
    external_id text NOT NULL,
    submission_id text NOT NULL,
    verdict text,
    score double precision,
    started_at timestamptz,
    finished_at timestamptz,
    frame jsonb NOT NULL,
    PRIMARY KEY (contest_id, source_contest_id, external_id),
    UNIQUE (contest_id, source_contest_id, submission_id, external_id),
    FOREIGN KEY (contest_id, source_contest_id, submission_id)
        REFERENCES judging_history_submissions(contest_id, source_contest_id, external_id)
);

ALTER TABLE judging_history_submissions ADD CONSTRAINT judging_history_effective_judgement
    FOREIGN KEY (contest_id, source_contest_id, external_id, effective_judgement_id)
    REFERENCES judging_history_judgements(contest_id, source_contest_id, submission_id, external_id)
    DEFERRABLE INITIALLY DEFERRED;

CREATE TABLE judging_history_runs (
    contest_id uuid NOT NULL,
    source_contest_id text NOT NULL,
    external_id text NOT NULL,
    judgement_id text NOT NULL,
    ordinal integer NOT NULL,
    verdict text,
    run_time double precision,
    finished_at timestamptz,
    frame jsonb NOT NULL,
    PRIMARY KEY (contest_id, source_contest_id, external_id),
    FOREIGN KEY (contest_id, source_contest_id, judgement_id)
        REFERENCES judging_history_judgements(contest_id, source_contest_id, external_id)
);
