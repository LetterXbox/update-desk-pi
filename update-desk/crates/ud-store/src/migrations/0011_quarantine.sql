-- Quiescence advisories and owner lifts (DESIGN 5.2). Both are insert-only:
-- an advisory is bound to (hold_id, quarantine_gen) and never lifts a
-- quarantine; a lift is the owner's claim, recorded with the advisory it
-- was made against, and releases that one hold.

CREATE TABLE quiescence_checks (
    seq            INTEGER PRIMARY KEY AUTOINCREMENT,
    hold_id        INTEGER NOT NULL REFERENCES resource_holds(hold_id),
    quarantine_gen INTEGER NOT NULL,
    outcome        TEXT NOT NULL CHECK (outcome IN ('busy', 'no_holder_seen', 'inconclusive')),
    detail         TEXT NOT NULL,
    at             TEXT NOT NULL
) STRICT;

CREATE TABLE lift_claims (
    seq            INTEGER PRIMARY KEY AUTOINCREMENT,
    hold_id        INTEGER NOT NULL REFERENCES resource_holds(hold_id),
    quarantine_gen INTEGER NOT NULL,
    advisory_seq   INTEGER REFERENCES quiescence_checks(seq),
    attestation    TEXT NOT NULL,
    at             TEXT NOT NULL
) STRICT;

CREATE TRIGGER quiescence_checks_no_change
BEFORE UPDATE ON quiescence_checks
BEGIN
    SELECT RAISE(ABORT, 'advisories are never changed');
END;
CREATE TRIGGER quiescence_checks_no_delete
BEFORE DELETE ON quiescence_checks
BEGIN
    SELECT RAISE(ABORT, 'advisories are never deleted');
END;
CREATE TRIGGER lift_claims_no_change
BEFORE UPDATE ON lift_claims
BEGIN
    SELECT RAISE(ABORT, 'lift claims are never changed');
END;
CREATE TRIGGER lift_claims_no_delete
BEFORE DELETE ON lift_claims
BEGIN
    SELECT RAISE(ABORT, 'lift claims are never deleted');
END;
