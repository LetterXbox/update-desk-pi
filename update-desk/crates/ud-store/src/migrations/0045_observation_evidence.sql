-- PLAN Task 28b Part 2 Batch 1b, review P302 §3 (owner decision 76): the
-- evidence class of an observation read through the transport login of a
-- host the owner declared to run without a root wrapper. Every such
-- reading is account evidence that Pi may influence, whether or not the
-- execution setting is on, with the policy revision in force and the time
-- it was classified. Like the observations it describes, a row is never
-- changed or removed: later checks or settings changes never upgrade it.
CREATE TABLE IF NOT EXISTS observation_evidence (
    seq         INTEGER NOT NULL PRIMARY KEY REFERENCES observations(seq),
    class       TEXT NOT NULL CHECK (class IN ('wrapperless_transport')),
    policy_rev  INTEGER NOT NULL CHECK (policy_rev >= 1),
    recorded_at TEXT NOT NULL
) STRICT;

CREATE TRIGGER IF NOT EXISTS observation_evidence_no_update
BEFORE UPDATE ON observation_evidence
BEGIN
    SELECT RAISE(ABORT, 'observation evidence classes are immutable');
END;

CREATE TRIGGER IF NOT EXISTS observation_evidence_no_delete
BEFORE DELETE ON observation_evidence
BEGIN
    SELECT RAISE(ABORT, 'observation evidence classes are never deleted');
END;
