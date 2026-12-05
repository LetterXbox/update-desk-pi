-- PLAN Task 33 Batch 2 (DESIGN 15.2.5): one host-operation lock per
-- machine.
--
-- 1. `host_machines`: each host's machine identity: the host key's
--    fingerprint, recorded when the enrolment is confirmed, and the SHA-256
--    of `/etc/machine-id` where the capability probe can read it. An
--    enrolment matching another host's on either is refused as a duplicate
--    (the store's check), which keeps the host-operation lock, fixed per
--    host id (`<host>/machine`), one per machine. Existing enrolments are
--    backfilled below from their recorded host keys.
--
-- 2. `host_locks`: the lock's durable, monotonic epoch, raised each time a
--    mutation or apt maintenance takes the lock, and the drain: while
--    `draining_since` is set, no read is admitted.
--
-- 3. `host_reads`: the reads in flight (scheduled health checks), each
--    with the epoch it was admitted under. A read is published only if, at
--    its end, the epoch is unchanged and no exclusive holder is present;
--    otherwise it is *overlapped* and discarded.
--
-- 4. `host_maintenance`: the apt maintenance that holds a lock exclusively
--    (the scheduled check's refresh and plan), at the lowest priority.
--
-- 5. `health_results`: each published health run of a tracked item.
CREATE TABLE IF NOT EXISTS host_machines (
    host_id           TEXT NOT NULL PRIMARY KEY,
    host_key          TEXT,
    machine_id_sha256 TEXT CHECK (machine_id_sha256 IS NULL OR length(machine_id_sha256) = 64),
    recorded_at       TEXT NOT NULL,
    -- Review P320-C2 (section 8 below).
    conflict          INTEGER NOT NULL DEFAULT 0 CHECK (conflict IN (0, 1))
) STRICT;

INSERT INTO host_machines(host_id, host_key, machine_id_sha256, recorded_at)
    SELECT host_id, fingerprint, NULL, enrolled_at FROM host_keys;

CREATE TABLE IF NOT EXISTS host_locks (
    lock_key       TEXT NOT NULL PRIMARY KEY,
    epoch          INTEGER NOT NULL CHECK (epoch >= 0),
    draining_since TEXT
) STRICT;

CREATE TRIGGER IF NOT EXISTS host_locks_monotonic
BEFORE UPDATE OF epoch ON host_locks
WHEN NEW.epoch < OLD.epoch
BEGIN
    SELECT RAISE(ABORT, 'a lock epoch only rises');
END;

CREATE TABLE IF NOT EXISTS host_reads (
    read_id     TEXT NOT NULL PRIMARY KEY,
    lock_key    TEXT NOT NULL,
    epoch       INTEGER NOT NULL,
    admitted_at TEXT NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS host_maintenance (
    lock_key   TEXT NOT NULL PRIMARY KEY,
    started_at TEXT NOT NULL,
    -- Review P320-C1: set when its holder ended while a request of it was
    -- not known to have ended (or the desk restarted): only the follower
    -- ends it then.
    left_at    TEXT
) STRICT;

CREATE TABLE IF NOT EXISTS health_results (
    seq         INTEGER PRIMARY KEY AUTOINCREMENT,
    record_id   TEXT NOT NULL,
    host_id     TEXT NOT NULL,
    at          TEXT NOT NULL,
    ok          INTEGER NOT NULL CHECK (ok IN (0, 1)),
    detail_json TEXT NOT NULL CHECK (json_valid(detail_json))
) STRICT;

CREATE TRIGGER IF NOT EXISTS health_results_immutable
BEFORE UPDATE ON health_results
BEGIN
    SELECT RAISE(ABORT, 'health results are immutable');
END;

-- 6. `run_recoveries` (DESIGN 15.2.5, 15.2.8 step 7, the coordinator's
--    ruling on Batch 2): the owner's recovery decision on a quarantined
--    run, taken over in one compare-and-set from the quarantined hold.
--    *Restore* reopens the run itself (ended or uncertain, back to
--    running), so its restore reads the backup the run took under its own
--    id and its calls go into its own ledger under ids that carry the
--    recovery's number; the row records what the run had been. *Accept
--    the host as it is* releases the lock, with the owner's attestation
--    (in `lift_claims`), and ends an uncertain run. A row is closed when
--    its run ends (the trigger below).
CREATE TABLE IF NOT EXISTS run_recoveries (
    run_id            TEXT NOT NULL REFERENCES item_runs(run_id),
    recovery          INTEGER NOT NULL CHECK (recovery >= 1),
    kind              TEXT NOT NULL CHECK (kind IN ('restore', 'accept')),
    hold_id           INTEGER NOT NULL,
    quarantine_gen    INTEGER NOT NULL,
    prior_state       TEXT NOT NULL CHECK (prior_state IN ('uncertain', 'ended')),
    prior_outcome     TEXT,
    prior_detail      TEXT,
    prior_ended_at    TEXT,
    prior_stop_at     TEXT,
    started_at        TEXT NOT NULL,
    outcome           TEXT,
    detail            TEXT,
    ended_at          TEXT,
    PRIMARY KEY (run_id, recovery),
    CHECK ((ended_at IS NULL) = (outcome IS NULL))
) STRICT;

CREATE TRIGGER IF NOT EXISTS run_recoveries_no_delete
BEFORE DELETE ON run_recoveries
BEGIN
    SELECT RAISE(ABORT, 'recoveries are never deleted');
END;

CREATE TRIGGER IF NOT EXISTS run_recoveries_closed_final
BEFORE UPDATE ON run_recoveries
WHEN OLD.ended_at IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'an ended recovery is final');
END;

-- A run reopened for an owner's Restore: from `ended` or `uncertain` back
-- to `running`, only while its open restore recovery exists. Otherwise the
-- rules of 0036 stand.
DROP TRIGGER IF EXISTS item_runs_forward;
CREATE TRIGGER item_runs_forward
BEFORE UPDATE OF state ON item_runs
WHEN NEW.state IS NOT OLD.state AND NOT (
       (OLD.state = 'claimed' AND NEW.state IN ('running', 'ended'))
    OR (OLD.state = 'running' AND NEW.state IN ('uncertain', 'ended'))
    OR (OLD.state = 'uncertain' AND NEW.state = 'ended')
    OR (OLD.state IN ('ended', 'uncertain') AND NEW.state = 'running'
        AND EXISTS (SELECT 1 FROM run_recoveries WHERE run_id = OLD.run_id
                    AND kind = 'restore' AND ended_at IS NULL)))
BEGIN
    SELECT RAISE(ABORT, 'an item run only moves forward');
END;

DROP TRIGGER IF EXISTS item_runs_ended_final;
CREATE TRIGGER item_runs_ended_final
BEFORE UPDATE ON item_runs
WHEN OLD.state = 'ended' AND NOT (
    NEW.state = 'running'
    AND EXISTS (SELECT 1 FROM run_recoveries WHERE run_id = OLD.run_id
                AND kind = 'restore' AND ended_at IS NULL))
BEGIN
    SELECT RAISE(ABORT, 'an ended item run is final');
END;

DROP TRIGGER IF EXISTS item_runs_identity;
CREATE TRIGGER item_runs_identity
BEFORE UPDATE ON item_runs
WHEN NEW.run_id IS NOT OLD.run_id OR NEW.batch_id IS NOT OLD.batch_id
  OR NEW.item_id IS NOT OLD.item_id OR NEW.lock_key IS NOT OLD.lock_key
  OR NEW.resources_json IS NOT OLD.resources_json OR NEW.claimed_at IS NOT OLD.claimed_at
  OR (OLD.started_at IS NOT NULL AND NEW.started_at IS NOT OLD.started_at)
  OR (OLD.stop_requested_at IS NOT NULL AND NEW.stop_requested_at IS NOT OLD.stop_requested_at
      AND NOT (NEW.stop_requested_at IS NULL AND NEW.state = 'running'
               AND OLD.state IN ('ended', 'uncertain')
               AND EXISTS (SELECT 1 FROM run_recoveries WHERE run_id = OLD.run_id
                           AND kind = 'restore' AND ended_at IS NULL)))
BEGIN
    SELECT RAISE(ABORT, 'an item run''s identity is immutable');
END;

-- A run's end closes its open recovery with the run's outcome.
CREATE TRIGGER IF NOT EXISTS run_recoveries_close
AFTER UPDATE OF state ON item_runs
WHEN NEW.state = 'ended'
BEGIN
    UPDATE run_recoveries SET outcome = NEW.outcome, detail = NEW.detail,
        ended_at = NEW.ended_at
    WHERE run_id = NEW.run_id AND ended_at IS NULL;
END;

-- Review P320-C5: a claim from before Batch 2 (`<host>/account:…`) that a
-- restart left resumes in the machine lock's domain: its key may move to
-- its host's `<host>/machine`, and nowhere else.
DROP TRIGGER IF EXISTS item_runs_identity;
CREATE TRIGGER item_runs_identity
BEFORE UPDATE ON item_runs
WHEN NEW.run_id IS NOT OLD.run_id OR NEW.batch_id IS NOT OLD.batch_id
  OR NEW.item_id IS NOT OLD.item_id
  OR (NEW.lock_key IS NOT OLD.lock_key
      AND NOT (OLD.state = 'claimed' AND instr(OLD.lock_key, '/account:') > 0
               AND NEW.lock_key = substr(OLD.lock_key, 1, instr(OLD.lock_key, '/account:') - 1)
                                  || '/machine'))
  OR NEW.resources_json IS NOT OLD.resources_json OR NEW.claimed_at IS NOT OLD.claimed_at
  OR (OLD.started_at IS NOT NULL AND NEW.started_at IS NOT OLD.started_at)
  OR (OLD.stop_requested_at IS NOT NULL AND NEW.stop_requested_at IS NOT OLD.stop_requested_at
      AND NOT (NEW.stop_requested_at IS NULL AND NEW.state = 'running'
               AND OLD.state IN ('ended', 'uncertain')
               AND EXISTS (SELECT 1 FROM run_recoveries WHERE run_id = OLD.run_id
                           AND kind = 'restore' AND ended_at IS NULL)))
BEGIN
    SELECT RAISE(ABORT, 'an item run''s identity is immutable');
END;

-- 7. Review P320-C1: `maintenance_requests`, the wrapper requests apt
--    maintenance sends (`apt-refresh`, `apt-keep`, `apt-plan`), each
--    recorded *running* before its `go` is signed, *ended* once a sealed
--    answer shows it ended or it is barred from starting. While one of a
--    lock's requests is not ended, its maintenance keeps the lock, across
--    a desk restart, and the desk follows it with sealed `status` reads.
CREATE TABLE IF NOT EXISTS maintenance_requests (
    request_id    TEXT NOT NULL PRIMARY KEY CHECK (length(request_id) = 32),
    lock_key      TEXT NOT NULL,
    host_id       TEXT NOT NULL,
    record_id     TEXT NOT NULL,
    check_id      TEXT NOT NULL,
    enrolment_rev INTEGER NOT NULL,
    verb          TEXT NOT NULL CHECK (verb IN ('apt-refresh', 'apt-keep', 'apt-plan')),
    -- Review P321-C3: what following it needs, whatever the card or the
    -- enrolment becomes: the catalog revision whose host card it was sent
    -- to (revisions are kept), the machine's host key and the request
    -- key's slot at the time.
    catalog_rev   INTEGER NOT NULL,
    -- Review P322-C2: the connection identity it was sent through (the
    -- digest of that revision's execution context: transport, login,
    -- destination and identity).
    connection    TEXT NOT NULL,
    host_key      TEXT,
    key_slot      TEXT NOT NULL,
    state         TEXT NOT NULL CHECK (state IN ('running', 'ended')),
    started_at    TEXT NOT NULL,
    ended_at      TEXT,
    CHECK ((state = 'ended') = (ended_at IS NOT NULL))
) STRICT;

-- 8. Review P320-C2: a machine identity shared by two existing enrolments
--    (found when 0047 backfills them) is a conflict: neither host is
--    claimed or maintained until the owner resolves it (re-enrols one, or
--    removes one).
UPDATE host_machines SET conflict = 1
WHERE host_key IS NOT NULL
  AND host_key IN (SELECT host_key FROM host_machines WHERE host_key IS NOT NULL
                   GROUP BY host_key HAVING count(*) > 1);
