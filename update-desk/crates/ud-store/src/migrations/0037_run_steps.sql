-- PLAN Task 28 Part B (DESIGN 14.5 *Steps*, *Coverage*, *Report*, 5.7).
--
-- `run_steps`: the record of a clicked item's run as the desk takes it
-- through its steps (record, back up, update, verify, fix, restore,
-- report): each step as it begins and ends, the run's covered set each
-- time it changes (the latest `covered` row is the run's covered set,
-- which every signed backup, restore and coverage-gated verb names), the
-- inventory of the account's packages before and after, what Pi reported
-- (never trusted: the desk verifies), and how an interrupted run was
-- found. The ledger (`run_commands`) keeps every command; this table keeps
-- what the desk decided between them, for the report (14.5 step 7) and
-- for the owner's decision on an interrupted run.
--
-- Append-only, as every table of 0036: a row is written once, never
-- changed or removed, and only while its run is *running* or *uncertain*;
-- an ended run's record is final. The insert guard covers the table's one
-- unique key (its primary key), so `INSERT OR REPLACE` replaces nothing
-- (review P202-C1's rule).
CREATE TABLE run_steps (
    run_id      TEXT NOT NULL REFERENCES item_runs(run_id),
    seq         INTEGER NOT NULL CHECK (seq >= 1),
    kind        TEXT NOT NULL CHECK (kind IN ('backup', 'covered', 'inventory', 'update',
                    'verify', 'fix', 'restore', 'discard', 'beyond_backup', 'report',
                    'stopped', 'interrupted')),
    detail_json TEXT NOT NULL CHECK (json_valid(detail_json)),
    at          TEXT NOT NULL,
    PRIMARY KEY (run_id, seq)
) STRICT, WITHOUT ROWID;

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
