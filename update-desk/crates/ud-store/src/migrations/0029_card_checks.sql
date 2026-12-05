-- The card checker (DESIGN 14.2; PLAN Task 25).
--
-- Each checker run is one row. It is claimed as `running` before anything
-- is acquired, in the transaction that counts the item's attempts, so two
-- runs cannot both take the last attempt; it is finished once, with the
-- stored input (the card, the enrolment revision, the evidence and every
-- host fact consulted, the checker and parser versions) and the result of
-- each step. A run that passed names the catalog revision it became.
-- `authored_by` is who wrote the card: `owner` for a card the owner wrote
-- or edited. Scheduled re-checks are rows too; only their older rows are
-- ever removed.
CREATE TABLE card_checks (
    id              INTEGER PRIMARY KEY,
    host_id         TEXT NOT NULL,
    record_id       TEXT NOT NULL,
    item_key        TEXT NOT NULL,
    origin          TEXT NOT NULL CHECK (origin IN ('assistant', 'owner', 'scheduled')),
    session_id      INTEGER REFERENCES discovery_sessions(id),
    authored_by     TEXT NOT NULL CHECK (authored_by IN ('assistant', 'owner')),
    state           TEXT NOT NULL
                    CHECK (state IN ('running', 'accepted', 'monitor_only', 'failed')),
    step            INTEGER CHECK (step BETWEEN 1 AND 7),
    class           TEXT,
    reason          TEXT,
    checker_version TEXT NOT NULL,
    input_json      TEXT,
    result_json     TEXT,
    catalog_rev     INTEGER REFERENCES catalog_revs(rev),
    created_at      TEXT NOT NULL,
    finished_at     TEXT,
    CHECK ((origin = 'assistant') = (session_id IS NOT NULL)),
    CHECK ((state = 'running') = (finished_at IS NULL)),
    CHECK (state = 'running' OR (input_json IS NOT NULL AND result_json IS NOT NULL)),
    CHECK (catalog_rev IS NULL OR state IN ('accepted', 'monitor_only'))
) STRICT;

CREATE INDEX card_checks_attempts ON card_checks(session_id, item_key);
CREATE INDEX card_checks_record ON card_checks(record_id, id);

-- An explicitly supplied id cannot replace a run (review P126).
CREATE TRIGGER card_checks_no_replace
BEFORE INSERT ON card_checks
WHEN EXISTS (SELECT 1 FROM card_checks WHERE id = NEW.id)
BEGIN
    SELECT RAISE(ABORT, 'checker runs are append-only');
END;

-- A run is finished once; then it is evidence and never changes.
CREATE TRIGGER card_checks_finished_once
BEFORE UPDATE ON card_checks
WHEN OLD.state <> 'running'
    OR NEW.id <> OLD.id OR NEW.host_id <> OLD.host_id OR NEW.record_id <> OLD.record_id
    OR NEW.item_key <> OLD.item_key OR NEW.origin <> OLD.origin
    OR NEW.session_id IS NOT OLD.session_id OR NEW.authored_by <> OLD.authored_by
    OR NEW.created_at <> OLD.created_at
BEGIN
    SELECT RAISE(ABORT, 'a finished checker run is immutable');
END;

-- Only finished scheduled re-checks are ever removed (their retention).
CREATE TRIGGER card_checks_no_delete
BEFORE DELETE ON card_checks
WHEN OLD.origin <> 'scheduled' OR OLD.state = 'running'
BEGIN
    SELECT RAISE(ABORT, 'checker runs are kept');
END;

-- An item whose attempts in a discovery session ended: the row reads
-- *Not tracked:* with the reason, and the last draft is kept for the owner
-- to edit (DESIGN 14.2 *Attempts*).
CREATE TABLE card_not_tracked (
    session_id INTEGER NOT NULL REFERENCES discovery_sessions(id),
    item_key   TEXT NOT NULL,
    host_id    TEXT NOT NULL,
    record_id  TEXT NOT NULL,
    check_id   INTEGER NOT NULL REFERENCES card_checks(id),
    reason     TEXT NOT NULL,
    draft      TEXT NOT NULL,
    at         TEXT NOT NULL,
    PRIMARY KEY (session_id, item_key)
) STRICT, WITHOUT ROWID;

CREATE TRIGGER card_not_tracked_no_update
BEFORE UPDATE ON card_not_tracked
BEGIN
    SELECT RAISE(ABORT, 'a Not tracked mark is immutable');
END;
