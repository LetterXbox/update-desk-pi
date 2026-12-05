-- Executor state (DESIGN 5.2). Items move by compare-and-set; dispatches are
-- recorded before a process starts and a step is never dispatched twice;
-- resource holds are durable rows whose quarantine survives restarts.
--
-- Item states: pending, claimed, ready, dispatched, step_done, verifying,
-- verified_installed, verify_mismatch, verify_unavailable, needs_decision,
-- step_failed, uncertain, not_started; effect-set members of an unpinned
-- step are `member` rows that only hold the record (gate 6).

ALTER TABLE batch_items ADD COLUMN claim_id TEXT;
ALTER TABLE batch_items ADD COLUMN lease_until TEXT;
ALTER TABLE batch_items ADD COLUMN step_index INTEGER NOT NULL DEFAULT 0;
ALTER TABLE batch_items ADD COLUMN detail TEXT;
ALTER TABLE batch_items ADD COLUMN updated_at TEXT;
UPDATE batch_items SET state = 'member' WHERE state = 'approved' AND item_id LIKE '%.m%';
UPDATE batch_items SET state = 'pending' WHERE state = 'approved';

ALTER TABLE batches ADD COLUMN stop_requested_at TEXT;

-- Durable per-resource quarantine generation; never reset.
CREATE TABLE resource_gens (
    resource TEXT PRIMARY KEY,
    gen      INTEGER NOT NULL
) STRICT;

CREATE TABLE resource_holds (
    hold_id        INTEGER PRIMARY KEY AUTOINCREMENT,
    resource       TEXT NOT NULL,
    batch_id       TEXT NOT NULL REFERENCES batches(batch_id),
    item_id        TEXT NOT NULL,
    dispatch_id    INTEGER,
    state          TEXT NOT NULL CHECK (state IN ('held', 'quarantined', 'released')),
    quarantine_gen INTEGER,
    since          TEXT NOT NULL,
    released_at    TEXT
) STRICT;
-- At most one active hold per resource.
CREATE UNIQUE INDEX resource_holds_active ON resource_holds(resource)
    WHERE state IN ('held', 'quarantined');

CREATE TABLE dispatches (
    dispatch_id    INTEGER PRIMARY KEY AUTOINCREMENT,
    batch_id       TEXT NOT NULL REFERENCES batches(batch_id),
    item_id        TEXT NOT NULL,
    step_id        TEXT NOT NULL UNIQUE,
    attempt        INTEGER NOT NULL CHECK (attempt = 1),
    dispatched_at  TEXT NOT NULL,
    exit_code      INTEGER,
    finished_at    TEXT,
    outcome        TEXT,
    stdout_sha256  TEXT,
    stderr_sha256  TEXT
) STRICT;

CREATE TRIGGER dispatches_no_delete
BEFORE DELETE ON dispatches
BEGIN
    SELECT RAISE(ABORT, 'dispatch records are never deleted');
END;

-- What happened to each item, for the Batches page: claims (step output,
-- exit codes) are kept apart from verification observations.
CREATE TABLE item_events (
    seq      INTEGER PRIMARY KEY AUTOINCREMENT,
    batch_id TEXT NOT NULL,
    item_id  TEXT NOT NULL,
    at       TEXT NOT NULL,
    kind     TEXT NOT NULL,
    detail   TEXT NOT NULL
) STRICT;
