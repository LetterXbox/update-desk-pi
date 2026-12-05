-- PLAN Task 28 review P228-C1.
--
-- 1. `signed_acts`: each root command whose `act` the desk signed, and
--    when that message expires (the host refuses it from then on), written
--    in the transaction that signs it (`Store::with_run_gate_recording`),
--    before the frame can leave the desk. A signed `act` the desk has no
--    record of could not be reconciled before a quarantine is lifted.
--    Ledgers from before this migration recorded no signing: each root
--    command already admitted is taken as signed with an expiry that never
--    passes, so only a sealed answer closes it.
--
-- 2. `request_closures`: a root command shown terminal on its host by a
--    sealed answer after its follower ended (the owner's lift reconciles
--    its run's outstanding commands, `ud_exec::dispatch::close_requests`):
--    *cancelled before start* (the desk's `cancel` closed an unclaimed id,
--    which bars every later `act` of it), *stopped after start*, *ended*
--    or *interrupted* (the unit gone; the id stays claimed).
--
-- Both are append-only: a row is written once and never changed or
-- removed, and `INSERT OR REPLACE` replaces nothing.

CREATE TABLE signed_acts (
    command_id TEXT PRIMARY KEY REFERENCES run_commands(command_id),
    expires_at TEXT NOT NULL
) STRICT, WITHOUT ROWID;

CREATE TRIGGER signed_acts_no_replace
BEFORE INSERT ON signed_acts
WHEN EXISTS (SELECT 1 FROM signed_acts WHERE command_id = NEW.command_id)
BEGIN
    SELECT RAISE(ABORT, 'a signed act is recorded once');
END;

CREATE TRIGGER signed_acts_no_update
BEFORE UPDATE ON signed_acts
BEGIN
    SELECT RAISE(ABORT, 'a signed act is recorded once');
END;

CREATE TRIGGER signed_acts_no_delete
BEFORE DELETE ON signed_acts
BEGIN
    SELECT RAISE(ABORT, 'a signed act is recorded once');
END;

INSERT INTO signed_acts(command_id, expires_at)
    SELECT command_id, '9999-12-31T23:59:59.999999Z' FROM run_commands WHERE kind = 'root';

CREATE TABLE request_closures (
    command_id TEXT PRIMARY KEY REFERENCES run_commands(command_id),
    state      TEXT NOT NULL CHECK (state IN ('cancelled_before_start', 'stopped_after_start',
                                              'ended', 'interrupted')),
    at         TEXT NOT NULL
) STRICT, WITHOUT ROWID;

CREATE TRIGGER request_closures_no_replace
BEFORE INSERT ON request_closures
WHEN EXISTS (SELECT 1 FROM request_closures WHERE command_id = NEW.command_id)
BEGIN
    SELECT RAISE(ABORT, 'a request closure is recorded once');
END;

CREATE TRIGGER request_closures_no_update
BEFORE UPDATE ON request_closures
BEGIN
    SELECT RAISE(ABORT, 'a request closure is recorded once');
END;

CREATE TRIGGER request_closures_no_delete
BEFORE DELETE ON request_closures
BEGIN
    SELECT RAISE(ABORT, 'a request closure is recorded once');
END;
