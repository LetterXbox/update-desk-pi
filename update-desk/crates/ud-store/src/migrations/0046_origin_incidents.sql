-- PLAN Task 33 Batch 1 (DESIGN 15.2.2, 15.2.8): the desk performs a
-- tracked apt row itself.
--
-- 1. `run_steps` gains two kinds: `origin`, the pre-start re-read of the
--    candidates' origins the click froze (and a renewal the update
--    records), and `capture`, the incident record a failed verification
--    saves before anything restores. SQLite cannot widen a CHECK, so the
--    table is rebuilt in place, its rows and triggers kept as 0037 made
--    them.
--
-- 2. `click_item_origin`: an apt item's candidates' origins as its click
--    froze them (JSON, `ud_root_proto::origin::AptOrigin` sorted by
--    package, every one established), one row per snapshot item that has
--    any, written in the snapshot's own transaction and, like the
--    snapshot, never changed or removed. No row: none frozen (any other
--    item, and every snapshot written before this revision, which the
--    desk's driver does not run).
--
-- 3. `incident_records`: the incident record of a run whose verification
--    failed (`ud-incident/1`, versioned data: each part collected, failed
--    or not attempted). Saved before the desk restores; updated once more
--    with the restore's results, then final (`finished_at`). One per run.
CREATE TABLE run_steps_v2 (
    run_id      TEXT NOT NULL REFERENCES item_runs(run_id),
    seq         INTEGER NOT NULL CHECK (seq >= 1),
    kind        TEXT NOT NULL CHECK (kind IN ('backup', 'covered', 'inventory', 'update',
                    'verify', 'fix', 'restore', 'discard', 'beyond_backup', 'report',
                    'stopped', 'interrupted', 'origin', 'capture')),
    detail_json TEXT NOT NULL CHECK (json_valid(detail_json)),
    at          TEXT NOT NULL,
    PRIMARY KEY (run_id, seq)
) STRICT, WITHOUT ROWID;

INSERT INTO run_steps_v2(run_id, seq, kind, detail_json, at)
    SELECT run_id, seq, kind, detail_json, at FROM run_steps;

DROP TABLE run_steps;

ALTER TABLE run_steps_v2 RENAME TO run_steps;

CREATE TRIGGER run_steps_no_replace
BEFORE INSERT ON run_steps
WHEN EXISTS (SELECT 1 FROM run_steps WHERE run_id = NEW.run_id AND seq = NEW.seq)
BEGIN
    SELECT RAISE(ABORT, 'run steps are immutable');
END;

CREATE TRIGGER run_steps_while_running
BEFORE INSERT ON run_steps
WHEN NOT EXISTS (SELECT 1 FROM item_runs WHERE run_id = NEW.run_id
                 AND state IN ('running', 'uncertain'))
BEGIN
    SELECT RAISE(ABORT, 'a run''s record is written only while it runs');
END;

CREATE TRIGGER run_steps_no_update
BEFORE UPDATE ON run_steps
BEGIN
    SELECT RAISE(ABORT, 'run steps are immutable');
END;

CREATE TRIGGER run_steps_no_delete
BEFORE DELETE ON run_steps
BEGIN
    SELECT RAISE(ABORT, 'run steps are never deleted');
END;

CREATE TABLE IF NOT EXISTS click_item_origin (
    batch_id     TEXT NOT NULL,
    item_id      TEXT NOT NULL,
    origins_json TEXT NOT NULL CHECK (json_valid(origins_json)),
    PRIMARY KEY (batch_id, item_id)
) STRICT, WITHOUT ROWID;

CREATE TRIGGER IF NOT EXISTS click_item_origin_no_update
BEFORE UPDATE ON click_item_origin
BEGIN
    SELECT RAISE(ABORT, 'click snapshot items are immutable');
END;

CREATE TRIGGER IF NOT EXISTS click_item_origin_no_delete
BEFORE DELETE ON click_item_origin
BEGIN
    SELECT RAISE(ABORT, 'click snapshot items are never deleted');
END;

CREATE TABLE IF NOT EXISTS incident_records (
    incident_id TEXT NOT NULL PRIMARY KEY,
    run_id      TEXT NOT NULL UNIQUE REFERENCES item_runs(run_id),
    schema      TEXT NOT NULL CHECK (schema = 'ud-incident/1'),
    record_json TEXT NOT NULL CHECK (json_valid(record_json)),
    saved_at    TEXT NOT NULL,
    finished_at TEXT
) STRICT;

-- Updated only while not final, and only its record and end; never
-- removed.
CREATE TRIGGER IF NOT EXISTS incident_records_final
BEFORE UPDATE ON incident_records
WHEN OLD.finished_at IS NOT NULL
    OR NEW.incident_id IS NOT OLD.incident_id
    OR NEW.run_id IS NOT OLD.run_id
    OR NEW.schema IS NOT OLD.schema
BEGIN
    SELECT RAISE(ABORT, 'an incident record is final');
END;

CREATE TRIGGER IF NOT EXISTS incident_records_no_delete
BEFORE DELETE ON incident_records
BEGIN
    SELECT RAISE(ABORT, 'incident records are never deleted');
END;
