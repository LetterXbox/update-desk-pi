-- PLAN Task 28 Part A (DESIGN 14.5 *Locks* and *Commands*, 5.7).
--
-- 1. The claim table of 5.2 holds the locks of clicked items too. Its
--    `batch_id` named only `batches`; a click's batch is in `click_batches`
--    (14.1). The table is rebuilt with that reference replaced by a trigger
--    accepting either, and so are the two tables that name its holds,
--    `quiescence_checks` and `lift_claims`, since a parent with rows that
--    children name cannot be dropped. Rows, ids, AUTOINCREMENT counters and
--    every guard of 0010 to 0013 and 0024 are kept, as 0028 rebuilt the
--    snapshot tables: new tables beside the old, filled, the old dropped
--    (children first; dropping a table drops its triggers and indexes), the
--    new renamed into place (a rename rewrites the foreign keys naming it).
--
-- 2. `item_runs`: one row per clicked item once the executor takes it up:
--    its claim of the host and account lock, its start, its time budget,
--    a Stop, and how it ended, including *not started* outcomes (14.1 item
--    6). The snapshot rows stay immutable; this row is the item's state.
--
-- 3. `run_commands`: the command ledger (14.5 *Commands*). Every
--    `ud_host_run` and `ud_root` call is a row, written and committed before
--    anything is sent, with Pi's tool-call id. At most one command of a run
--    is running, a tool-call id appears once per run, and a command's end
--    is recorded once.
--
-- Every append-only table here has a `BEFORE INSERT` trigger covering each
-- of its unique keys, partial indexes included, so `INSERT OR REPLACE`
-- replaces nothing. Review P202-C1 added the ledger's one-running index to
-- its trigger, and review P204-C3 the ledger's `recover_by`; this migration
-- was not yet released, so it was edited in place.

CREATE TABLE resource_holds_v2 (
    hold_id        INTEGER PRIMARY KEY AUTOINCREMENT,
    resource       TEXT NOT NULL,
    batch_id       TEXT NOT NULL,
    item_id        TEXT NOT NULL,
    dispatch_id    INTEGER,
    state          TEXT NOT NULL CHECK (state IN ('held', 'quarantined', 'released')),
    quarantine_gen INTEGER,
    since          TEXT NOT NULL,
    released_at    TEXT,
    reason         TEXT
) STRICT;

CREATE TABLE quiescence_checks_v2 (
    seq            INTEGER PRIMARY KEY AUTOINCREMENT,
    hold_id        INTEGER NOT NULL REFERENCES resource_holds_v2(hold_id),
    quarantine_gen INTEGER NOT NULL,
    outcome        TEXT NOT NULL CHECK (outcome IN ('busy', 'no_holder_seen', 'inconclusive')),
    detail         TEXT NOT NULL,
    at             TEXT NOT NULL
) STRICT;

CREATE TABLE lift_claims_v2 (
    seq            INTEGER PRIMARY KEY AUTOINCREMENT,
    hold_id        INTEGER NOT NULL REFERENCES resource_holds_v2(hold_id),
    quarantine_gen INTEGER NOT NULL,
    advisory_seq   INTEGER REFERENCES quiescence_checks_v2(seq),
    attestation    TEXT NOT NULL,
    at             TEXT NOT NULL
) STRICT;

INSERT INTO resource_holds_v2 SELECT hold_id, resource, batch_id, item_id, dispatch_id, state,
    quarantine_gen, since, released_at, reason FROM resource_holds;
INSERT INTO quiescence_checks_v2 SELECT seq, hold_id, quarantine_gen, outcome, detail, at
    FROM quiescence_checks;
INSERT INTO lift_claims_v2 SELECT seq, hold_id, quarantine_gen, advisory_seq, attestation, at
    FROM lift_claims;

-- AUTOINCREMENT never reuses an id: each new table's counter starts where
-- the old one's was, not only at its largest copied id.
INSERT INTO sqlite_sequence(name, seq)
    SELECT n.new_name, 0 FROM (SELECT 'resource_holds_v2' AS new_name
        UNION ALL SELECT 'quiescence_checks_v2' UNION ALL SELECT 'lift_claims_v2') n
    WHERE NOT EXISTS (SELECT 1 FROM sqlite_sequence s WHERE s.name = n.new_name);
UPDATE sqlite_sequence SET seq = max(seq, coalesce(
        (SELECT o.seq FROM sqlite_sequence o WHERE o.name = 'resource_holds'), 0))
    WHERE name = 'resource_holds_v2';
UPDATE sqlite_sequence SET seq = max(seq, coalesce(
        (SELECT o.seq FROM sqlite_sequence o WHERE o.name = 'quiescence_checks'), 0))
    WHERE name = 'quiescence_checks_v2';
UPDATE sqlite_sequence SET seq = max(seq, coalesce(
        (SELECT o.seq FROM sqlite_sequence o WHERE o.name = 'lift_claims'), 0))
    WHERE name = 'lift_claims_v2';

DROP TABLE lift_claims;
DROP TABLE quiescence_checks;
DROP TABLE resource_holds;

ALTER TABLE resource_holds_v2 RENAME TO resource_holds;
ALTER TABLE quiescence_checks_v2 RENAME TO quiescence_checks;
ALTER TABLE lift_claims_v2 RENAME TO lift_claims;

-- 0010: at most one active hold per resource.
CREATE UNIQUE INDEX resource_holds_active ON resource_holds(resource)
    WHERE state IN ('held', 'quarantined');

-- The reference this rebuild replaces: a hold names an approved batch or a
-- click's batch.
CREATE TRIGGER resource_holds_batch_exists
BEFORE INSERT ON resource_holds
WHEN NOT EXISTS (SELECT 1 FROM batches WHERE batch_id = NEW.batch_id)
 AND NOT EXISTS (SELECT 1 FROM click_batches WHERE batch_id = NEW.batch_id)
BEGIN
    SELECT RAISE(ABORT, 'a hold names an existing batch');
END;

-- 0013.
CREATE TRIGGER resource_holds_no_replace
BEFORE INSERT ON resource_holds
WHEN EXISTS (SELECT 1 FROM resource_holds
             WHERE hold_id = NEW.hold_id
                OR (resource = NEW.resource AND state IN ('held', 'quarantined')
                    AND NEW.state IN ('held', 'quarantined')))
BEGIN
    SELECT RAISE(ABORT, 'resource holds are immutable');
END;

-- 0012.
CREATE TRIGGER resource_holds_no_delete
BEFORE DELETE ON resource_holds
BEGIN
    SELECT RAISE(ABORT, 'resource holds are never deleted');
END;

CREATE TRIGGER resource_holds_identity
BEFORE UPDATE ON resource_holds
WHEN NEW.hold_id IS NOT OLD.hold_id OR NEW.resource IS NOT OLD.resource
  OR NEW.batch_id IS NOT OLD.batch_id OR NEW.item_id IS NOT OLD.item_id
  OR NEW.since IS NOT OLD.since
  OR (OLD.quarantine_gen IS NOT NULL AND NEW.quarantine_gen IS NOT OLD.quarantine_gen)
BEGIN
    SELECT RAISE(ABORT, 'resource hold identity is immutable');
END;

CREATE TRIGGER resource_holds_state
BEFORE UPDATE ON resource_holds
WHEN OLD.state = 'released'
  OR (OLD.state = 'quarantined' AND NEW.state = 'held')
BEGIN
    SELECT RAISE(ABORT, 'resource hold state cannot go back');
END;

CREATE TRIGGER quiescence_checks_no_replace
BEFORE INSERT ON quiescence_checks
WHEN EXISTS (SELECT 1 FROM quiescence_checks WHERE seq = NEW.seq)
BEGIN
    SELECT RAISE(ABORT, 'advisories are never changed');
END;

CREATE TRIGGER lift_claims_no_replace
BEFORE INSERT ON lift_claims
WHEN EXISTS (SELECT 1 FROM lift_claims WHERE seq = NEW.seq)
BEGIN
    SELECT RAISE(ABORT, 'lift claims are never changed');
END;

-- 0011.
CREATE TRIGGER quiescence_checks_no_change
BEFORE UPDATE ON quiescence_checks
BEGIN
    SELECT RAISE(ABORT, 'advisories are never changed');
END;
CREATE TRIGGER quiescence_checks_no_delete
BEFORE DELETE ON quiescence_checks
BEGIN
    SELECT RAISE(ABORT, 'advisories are never deleted');
END;
CREATE TRIGGER lift_claims_no_change
BEFORE UPDATE ON lift_claims
BEGIN
    SELECT RAISE(ABORT, 'lift claims are never changed');
END;
CREATE TRIGGER lift_claims_no_delete
BEFORE DELETE ON lift_claims
BEGIN
    SELECT RAISE(ABORT, 'lift claims are never deleted');
END;

-- 2. The item's run. States: `claimed` (the lock is held, the pre-start
-- checks of 14.1 item 6 run), `running`, `uncertain` (5.7: its holds are
-- quarantined; only the owner's decision ends it) and `ended`, with its
-- outcome. `run_id` is one plain path component, as the wrapper's backup
-- store needs (14.4 *As built (Part D1)*).
CREATE TABLE item_runs (
    run_id            TEXT PRIMARY KEY CHECK (length(run_id) = 32),
    batch_id          TEXT NOT NULL,
    item_id           TEXT NOT NULL,
    lock_key          TEXT NOT NULL,
    resources_json    TEXT NOT NULL,
    state             TEXT NOT NULL CHECK (state IN ('claimed', 'running', 'uncertain', 'ended')),
    outcome           TEXT CHECK (outcome IS NULL OR length(outcome) BETWEEN 1 AND 64),
    detail            TEXT,
    claimed_at        TEXT NOT NULL,
    started_at        TEXT,
    budget_until      TEXT,
    stop_requested_at TEXT,
    ended_at          TEXT,
    UNIQUE (batch_id, item_id),
    FOREIGN KEY (batch_id, item_id) REFERENCES click_items(batch_id, item_id),
    CHECK ((state = 'ended') = (outcome IS NOT NULL AND ended_at IS NOT NULL)),
    CHECK (state NOT IN ('running', 'uncertain') OR (started_at IS NOT NULL AND budget_until IS NOT NULL))
) STRICT, WITHOUT ROWID;

CREATE TRIGGER item_runs_no_replace
BEFORE INSERT ON item_runs
WHEN EXISTS (SELECT 1 FROM item_runs WHERE run_id = NEW.run_id
             OR (batch_id = NEW.batch_id AND item_id = NEW.item_id))
BEGIN
    SELECT RAISE(ABORT, 'an item has one run');
END;

CREATE TRIGGER item_runs_no_delete
BEFORE DELETE ON item_runs
BEGIN
    SELECT RAISE(ABORT, 'item runs are never deleted');
END;

CREATE TRIGGER item_runs_identity
BEFORE UPDATE ON item_runs
WHEN NEW.run_id IS NOT OLD.run_id OR NEW.batch_id IS NOT OLD.batch_id
  OR NEW.item_id IS NOT OLD.item_id OR NEW.lock_key IS NOT OLD.lock_key
  OR NEW.resources_json IS NOT OLD.resources_json OR NEW.claimed_at IS NOT OLD.claimed_at
  OR (OLD.started_at IS NOT NULL AND NEW.started_at IS NOT OLD.started_at)
  OR (OLD.stop_requested_at IS NOT NULL AND NEW.stop_requested_at IS NOT OLD.stop_requested_at)
BEGIN
    SELECT RAISE(ABORT, 'an item run''s identity is immutable');
END;

-- Forward only: claimed -> running or ended; running -> uncertain or ended;
-- uncertain -> ended (the owner's decision); ended is final.
CREATE TRIGGER item_runs_forward
BEFORE UPDATE OF state ON item_runs
WHEN NEW.state IS NOT OLD.state AND NOT (
       (OLD.state = 'claimed' AND NEW.state IN ('running', 'ended'))
    OR (OLD.state = 'running' AND NEW.state IN ('uncertain', 'ended'))
    OR (OLD.state = 'uncertain' AND NEW.state = 'ended'))
BEGIN
    SELECT RAISE(ABORT, 'an item run only moves forward');
END;

CREATE TRIGGER item_runs_ended_final
BEFORE UPDATE ON item_runs
WHEN OLD.state = 'ended'
BEGIN
    SELECT RAISE(ABORT, 'an ended item run is final');
END;

-- 3. The command ledger. `command_id` is 128 random bits in hex; a root
-- call's is its request id (14.5 *Identity*). `request_sha256` is the
-- SHA-256 of `request_json`, which a repeated tool-call id must match.
CREATE TABLE run_commands (
    command_id     TEXT PRIMARY KEY CHECK (length(command_id) = 32),
    run_id         TEXT NOT NULL REFERENCES item_runs(run_id),
    seq            INTEGER NOT NULL CHECK (seq >= 1),
    tool_call_id   TEXT NOT NULL CHECK (length(tool_call_id) BETWEEN 1 AND 128),
    kind           TEXT NOT NULL CHECK (kind IN ('host', 'root')),
    account        TEXT NOT NULL,
    request_json   TEXT NOT NULL,
    request_sha256 TEXT NOT NULL CHECK (length(request_sha256) = 64),
    state          TEXT NOT NULL CHECK (state IN ('running', 'finished', 'uncertain')),
    admitted_at    TEXT NOT NULL,
    deadline_at    TEXT NOT NULL,
    finished_at    TEXT,
    result_json    TEXT,
    -- When the desk must have established how the command ended, or call
    -- it uncertain (review P204-C3): set while it runs, and only ever
    -- moved earlier, so a follower started again after a restart keeps
    -- the bound.
    recover_by     TEXT,
    UNIQUE (run_id, seq),
    UNIQUE (run_id, tool_call_id),
    CHECK ((state = 'running') = (finished_at IS NULL))
) STRICT, WITHOUT ROWID;

-- One command of a run at a time (14.5 *Admission*).
CREATE UNIQUE INDEX run_commands_one_running ON run_commands(run_id)
    WHERE state = 'running';

-- Every unique key of the ledger, the partial index above included (review
-- P202-C1): `INSERT OR REPLACE` overrides any conflict clause a constraint
-- declares, and with recursive triggers off the rows it replaces fire no
-- delete trigger, so this trigger, run before the conflict is resolved, is
-- what keeps a row from being replaced. A unique key added to this table
-- must be added here too (`ud-store/tests/runs.rs` checks every one).
CREATE TRIGGER run_commands_no_replace
BEFORE INSERT ON run_commands
WHEN EXISTS (SELECT 1 FROM run_commands WHERE command_id = NEW.command_id
             OR (run_id = NEW.run_id AND (seq = NEW.seq OR tool_call_id = NEW.tool_call_id
                 OR (state = 'running' AND NEW.state = 'running'))))
BEGIN
    SELECT RAISE(ABORT, 'ledger commands are immutable');
END;

CREATE TRIGGER run_commands_no_delete
BEFORE DELETE ON run_commands
BEGIN
    SELECT RAISE(ABORT, 'ledger commands are never deleted');
END;

CREATE TRIGGER run_commands_end_once
BEFORE UPDATE ON run_commands
WHEN OLD.state <> 'running'
  OR NEW.command_id IS NOT OLD.command_id OR NEW.run_id IS NOT OLD.run_id
  OR NEW.seq IS NOT OLD.seq OR NEW.tool_call_id IS NOT OLD.tool_call_id
  OR NEW.kind IS NOT OLD.kind OR NEW.account IS NOT OLD.account
  OR NEW.request_json IS NOT OLD.request_json OR NEW.request_sha256 IS NOT OLD.request_sha256
  OR NEW.admitted_at IS NOT OLD.admitted_at OR NEW.deadline_at IS NOT OLD.deadline_at
  OR (OLD.recover_by IS NOT NULL AND (NEW.recover_by IS NULL OR NEW.recover_by > OLD.recover_by))
BEGIN
    SELECT RAISE(ABORT, 'a ledger command is recorded once and ends once');
END;
