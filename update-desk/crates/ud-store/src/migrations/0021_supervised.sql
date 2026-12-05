-- Supervised runs (DESIGN 5.3; PLAN Task 21).
--
-- `task_owner` is the desk task working on a supervised item, or NULL. An
-- item handed back between steps is `ready` with no owner; its `lease_until`
-- is then the supervision deadline. `stop_requested_at` on an item is set by
-- the assistant's `needs_decision` report and, like the batch's flag, blocks
-- only forward motion.
ALTER TABLE batch_items ADD COLUMN task_owner TEXT;
ALTER TABLE batch_items ADD COLUMN stop_requested_at TEXT;

-- Every panel Stop increments its conversation's stop generation in the
-- transaction recording it, so a binding that read the generation before
-- the Stop fails.
ALTER TABLE conversations ADD COLUMN stop_gen INTEGER NOT NULL DEFAULT 0;

-- The conversation a delegation was bound in.
ALTER TABLE batch_delegations ADD COLUMN conversation INTEGER;

-- One row per `ud_step_next` call: the key is the launch id with Pi's
-- `toolCallId`. The answer is written once, when the request leaves
-- `in_flight`; a duplicate only reads it.
CREATE TABLE step_requests (
    request_id  TEXT PRIMARY KEY,
    batch_id    TEXT NOT NULL REFERENCES batches(batch_id),
    launch_id   TEXT NOT NULL,
    item_id     TEXT,
    dispatch_id INTEGER REFERENCES dispatches(dispatch_id),
    state       TEXT NOT NULL CHECK (state IN ('in_flight', 'done', 'interrupted')),
    answer      TEXT,
    created_at  TEXT NOT NULL,
    answered_at TEXT,
    CHECK ((state = 'in_flight') = (answer IS NULL))
) STRICT;
-- At most one request of a batch in flight.
CREATE UNIQUE INDEX step_requests_in_flight ON step_requests(batch_id)
    WHERE state = 'in_flight';

CREATE TRIGGER step_requests_no_replace
BEFORE INSERT ON step_requests
WHEN EXISTS (SELECT 1 FROM step_requests WHERE request_id = NEW.request_id)
BEGIN
    SELECT RAISE(ABORT, 'step requests are immutable');
END;

CREATE TRIGGER step_requests_no_delete
BEFORE DELETE ON step_requests
BEGIN
    SELECT RAISE(ABORT, 'step requests are never deleted');
END;

-- Identity is fixed; the item and dispatch links are set once; an answer is
-- written once.
CREATE TRIGGER step_requests_once
BEFORE UPDATE ON step_requests
WHEN NEW.request_id IS NOT OLD.request_id OR NEW.batch_id IS NOT OLD.batch_id
  OR NEW.launch_id IS NOT OLD.launch_id OR NEW.created_at IS NOT OLD.created_at
  OR (OLD.item_id IS NOT NULL AND NEW.item_id IS NOT OLD.item_id)
  OR (OLD.dispatch_id IS NOT NULL AND NEW.dispatch_id IS NOT OLD.dispatch_id)
  OR OLD.state <> 'in_flight'
BEGIN
    SELECT RAISE(ABORT, 'a step request is answered once');
END;

-- Delegations: one per batch, never deleted, and a revocation is final.
CREATE TRIGGER batch_delegations_no_replace
BEFORE INSERT ON batch_delegations
WHEN EXISTS (SELECT 1 FROM batch_delegations WHERE batch_id = NEW.batch_id)
BEGIN
    SELECT RAISE(ABORT, 'a batch is delegated once');
END;

CREATE TRIGGER batch_delegations_no_delete
BEFORE DELETE ON batch_delegations
BEGIN
    SELECT RAISE(ABORT, 'delegations are never deleted');
END;

CREATE TRIGGER batch_delegations_final
BEFORE UPDATE ON batch_delegations
WHEN NEW.batch_id IS NOT OLD.batch_id OR NEW.launch_id IS NOT OLD.launch_id
  OR NEW.bound_at IS NOT OLD.bound_at OR NEW.conversation IS NOT OLD.conversation
  OR OLD.revoked_at IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'a delegation is revoked once');
END;
