-- PLAN Task 28 review P229: no root action starts on a single frame.
--
-- From this revision the wrapper's `act` only claims its request id and
-- answers *claimed* with a claim nonce; a second signed message, `go`,
-- naming that nonce, starts the unit. A signed `act` alone starts nothing,
-- so it is no longer an authorisation the desk must reconcile; a signed
-- `go` is.
--
-- 1. `signed_gos`: each root command whose `go` the desk signed, and when
--    that message expires, written in the transaction that signs it
--    (`Store::with_run_gate_recording`), before the frame can leave the
--    desk. Only for a command whose `act` was signed (`signed_acts`); at
--    most one `go` per command. A command with a `go` and no sealed
--    terminal evidence is outstanding: it holds its run's quarantine, with
--    no expiry fallback.
--
-- 2. `single_phase_acts`: every `act` signed before this migration, the
--    0039 backfill (`act`s of ledgers older than 0039, recorded as never
--    expiring) and every `act` the 0039-era desk signed alike. That
--    desk's wrapper started a unit on the `act` alone, so each of them may
--    have started. Each stays outstanding until a sealed answer recorded
--    since (`request_closures`) shows it terminal; a finished result of
--    its follower counts only when it is `not_signed` (nothing was sent),
--    never `refused` (review P229-C3: a pre-P227 `refused` could hide a
--    running first invocation) and never by expiry. No installation exists
--    from before this revision; the rule is sound regardless.
--
-- Both are append-only: a row is written once and never changed or
-- removed; `single_phase_acts` takes rows only here.

CREATE TABLE signed_gos (
    command_id TEXT PRIMARY KEY REFERENCES signed_acts(command_id),
    expires_at TEXT NOT NULL
) STRICT, WITHOUT ROWID;

CREATE TRIGGER signed_gos_no_replace
BEFORE INSERT ON signed_gos
WHEN EXISTS (SELECT 1 FROM signed_gos WHERE command_id = NEW.command_id)
BEGIN
    SELECT RAISE(ABORT, 'a signed go is recorded once');
END;

CREATE TRIGGER signed_gos_no_update
BEFORE UPDATE ON signed_gos
BEGIN
    SELECT RAISE(ABORT, 'a signed go is recorded once');
END;

CREATE TRIGGER signed_gos_no_delete
BEFORE DELETE ON signed_gos
BEGIN
    SELECT RAISE(ABORT, 'a signed go is recorded once');
END;

CREATE TABLE single_phase_acts (
    command_id TEXT PRIMARY KEY REFERENCES signed_acts(command_id)
) STRICT, WITHOUT ROWID;

INSERT INTO single_phase_acts(command_id) SELECT command_id FROM signed_acts;

CREATE TRIGGER single_phase_acts_no_insert
BEFORE INSERT ON single_phase_acts
BEGIN
    SELECT RAISE(ABORT, 'single-phase acts are recorded only by migration 0040');
END;

CREATE TRIGGER single_phase_acts_no_update
BEFORE UPDATE ON single_phase_acts
BEGIN
    SELECT RAISE(ABORT, 'single-phase acts are recorded only by migration 0040');
END;

CREATE TRIGGER single_phase_acts_no_delete
BEFORE DELETE ON single_phase_acts
BEGIN
    SELECT RAISE(ABORT, 'single-phase acts are recorded only by migration 0040');
END;
