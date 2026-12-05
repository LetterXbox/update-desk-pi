-- What the scheduler did with each due instant (DESIGN 3.4): ran on time,
-- ran once as a catch-up, or recorded as missed. Append-only.

CREATE TABLE schedule_runs (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    due_at       TEXT NOT NULL UNIQUE,
    schedule_rev INTEGER NOT NULL,
    outcome      TEXT NOT NULL CHECK (outcome IN ('scheduled', 'catch_up', 'missed')),
    check_id     INTEGER,
    recorded_at  TEXT NOT NULL
) STRICT;

CREATE TRIGGER schedule_runs_no_update BEFORE UPDATE ON schedule_runs
BEGIN SELECT RAISE(ABORT, 'schedule runs are append-only'); END;
CREATE TRIGGER schedule_runs_no_delete BEFORE DELETE ON schedule_runs
BEGIN SELECT RAISE(ABORT, 'schedule runs are append-only'); END;
