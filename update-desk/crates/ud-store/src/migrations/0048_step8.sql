-- PLAN Task 33 Batch 3 (DESIGN 15.2.7): the checker's step 8, *the card's
-- checks pass now*. A checker run may now end at step 8, failed or monitor
-- only (a check whose read was unavailable, a command check awaiting the
-- owner's approval), so `card_checks.step` takes 1 to 8. SQLite cannot
-- change a CHECK, so the table is rebuilt with its rows, its indexes and
-- its triggers, and so is `card_not_tracked`, which refers to it. (Batch 4's
-- migration is 0049.)
CREATE TABLE card_checks_v2 (
    id              INTEGER PRIMARY KEY,
    host_id         TEXT NOT NULL,
    record_id       TEXT NOT NULL,
    item_key        TEXT NOT NULL,
    origin          TEXT NOT NULL CHECK (origin IN ('assistant', 'owner', 'scheduled')),
    session_id      INTEGER REFERENCES discovery_sessions(id),
    authored_by     TEXT NOT NULL CHECK (authored_by IN ('assistant', 'owner')),
    state           TEXT NOT NULL
                    CHECK (state IN ('running', 'accepted', 'monitor_only', 'failed')),
    step            INTEGER CHECK (step BETWEEN 1 AND 8),
    class           TEXT,
    reason          TEXT,
    checker_version TEXT NOT NULL,
    input_json      TEXT,
    result_json     TEXT,
    catalog_rev     INTEGER REFERENCES catalog_revs(rev),
    created_at      TEXT NOT NULL,
    finished_at     TEXT,
    card_sha256     TEXT CHECK (card_sha256 IS NULL OR length(card_sha256) = 64),
    abandoned_at    TEXT,
    card            TEXT,
    enrolment_rev   INTEGER,
    settings_sha256 TEXT CHECK (settings_sha256 IS NULL OR length(settings_sha256) = 64),
    installed_obs   INTEGER REFERENCES observations(seq),
    upstream_obs    INTEGER REFERENCES observations(seq),
    CHECK ((origin = 'assistant') = (session_id IS NOT NULL)),
    CHECK ((state = 'running') = (finished_at IS NULL)),
    CHECK (state = 'running' OR (input_json IS NOT NULL AND result_json IS NOT NULL)),
    CHECK (catalog_rev IS NULL OR state IN ('accepted', 'monitor_only'))
) STRICT;

INSERT INTO card_checks_v2(id, host_id, record_id, item_key, origin, session_id, authored_by,
        state, step, class, reason, checker_version, input_json, result_json, catalog_rev,
        created_at, finished_at, card_sha256, abandoned_at, card, enrolment_rev,
        settings_sha256, installed_obs, upstream_obs)
    SELECT id, host_id, record_id, item_key, origin, session_id, authored_by, state, step,
        class, reason, checker_version, input_json, result_json, catalog_rev, created_at,
        finished_at, card_sha256, abandoned_at, card, enrolment_rev, settings_sha256,
        installed_obs, upstream_obs
    FROM card_checks;

CREATE TABLE card_not_tracked_v2 (
    session_id INTEGER NOT NULL REFERENCES discovery_sessions(id),
    item_key   TEXT NOT NULL,
    host_id    TEXT NOT NULL,
    record_id  TEXT NOT NULL,
    check_id   INTEGER NOT NULL REFERENCES card_checks_v2(id),
    reason     TEXT NOT NULL,
    draft      TEXT NOT NULL,
    at         TEXT NOT NULL,
    PRIMARY KEY (session_id, item_key)
) STRICT, WITHOUT ROWID;

INSERT INTO card_not_tracked_v2 SELECT session_id, item_key, host_id, record_id, check_id,
    reason, draft, at FROM card_not_tracked;

DROP TABLE card_not_tracked;
DROP TABLE card_checks;
ALTER TABLE card_checks_v2 RENAME TO card_checks;
ALTER TABLE card_not_tracked_v2 RENAME TO card_not_tracked;

CREATE INDEX card_checks_attempts ON card_checks(session_id, item_key);
CREATE INDEX card_checks_record ON card_checks(record_id, id);
CREATE INDEX card_checks_card ON card_checks(record_id, card_sha256, id);
CREATE INDEX card_checks_running ON card_checks(session_id, item_key, state, created_at);

CREATE TRIGGER card_checks_no_replace
BEFORE INSERT ON card_checks
WHEN EXISTS (SELECT 1 FROM card_checks WHERE id = NEW.id)
BEGIN
    SELECT RAISE(ABORT, 'checker runs are append-only');
END;

CREATE TRIGGER card_checks_finished_once
BEFORE UPDATE ON card_checks
WHEN OLD.state <> 'running' OR OLD.abandoned_at IS NOT NULL
    OR (NEW.abandoned_at IS NOT NULL AND NEW.state <> 'running')
    OR NEW.id <> OLD.id OR NEW.host_id <> OLD.host_id OR NEW.record_id <> OLD.record_id
    OR NEW.item_key <> OLD.item_key OR NEW.origin <> OLD.origin
    OR NEW.session_id IS NOT OLD.session_id OR NEW.authored_by <> OLD.authored_by
    OR NEW.created_at <> OLD.created_at OR NEW.card_sha256 IS NOT OLD.card_sha256
    OR NEW.card IS NOT OLD.card OR NEW.enrolment_rev IS NOT OLD.enrolment_rev
    OR NEW.settings_sha256 IS NOT OLD.settings_sha256
BEGIN
    SELECT RAISE(ABORT, 'a finished or abandoned checker run is immutable');
END;

CREATE TRIGGER card_checks_no_delete
BEFORE DELETE ON card_checks
WHEN OLD.origin <> 'scheduled' OR OLD.state = 'running'
BEGIN
    SELECT RAISE(ABORT, 'checker runs are kept');
END;

CREATE TRIGGER card_not_tracked_no_update
BEFORE UPDATE ON card_not_tracked
BEGIN
    SELECT RAISE(ABORT, 'a Not tracked mark is immutable');
END;
