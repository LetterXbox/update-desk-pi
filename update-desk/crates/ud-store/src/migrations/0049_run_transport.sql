-- Review P329's ruling (a), the coordinator's follow-up: `run_steps`
-- gains the kind `transport`, what the run's transport noted about how it
-- reached the host: a run's SSH commands that could not share one
-- connection (the control socket's path too long, or its master
-- connection not opened), so that each logged in on its own. A fallback,
-- never a refusal, recorded so that it is not silent. SQLite cannot widen
-- a CHECK, so the table is rebuilt in place, its rows and triggers kept
-- as 0046 made them.
CREATE TABLE run_steps_v3 (
    run_id      TEXT NOT NULL REFERENCES item_runs(run_id),
    seq         INTEGER NOT NULL CHECK (seq >= 1),
    kind        TEXT NOT NULL CHECK (kind IN ('backup', 'covered', 'inventory', 'update',
                    'verify', 'fix', 'restore', 'discard', 'beyond_backup', 'report',
                    'stopped', 'interrupted', 'origin', 'capture', 'transport')),
    detail_json TEXT NOT NULL CHECK (json_valid(detail_json)),
    at          TEXT NOT NULL,
    PRIMARY KEY (run_id, seq)
) STRICT, WITHOUT ROWID;

INSERT INTO run_steps_v3(run_id, seq, kind, detail_json, at)
    SELECT run_id, seq, kind, detail_json, at FROM run_steps;

DROP TABLE run_steps;

ALTER TABLE run_steps_v3 RENAME TO run_steps;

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
