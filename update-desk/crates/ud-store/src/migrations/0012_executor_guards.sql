-- Review P17-C6: the executor's history gets the guards P16-C1 gave
-- approvals. `INSERT OR REPLACE` and upserts delete or rewrite a
-- conflicting row without firing delete triggers (recursive triggers are
-- off), so every insert that collides with an existing row is refused, and
-- identity columns never change.

-- Dispatches: one row per step, identity fixed, exit recorded once.
CREATE TRIGGER dispatches_no_replace
BEFORE INSERT ON dispatches
WHEN EXISTS (SELECT 1 FROM dispatches
             WHERE dispatch_id = NEW.dispatch_id OR step_id = NEW.step_id)
BEGIN
    SELECT RAISE(ABORT, 'dispatch records are immutable');
END;

CREATE TRIGGER dispatches_identity
BEFORE UPDATE ON dispatches
WHEN NEW.dispatch_id IS NOT OLD.dispatch_id OR NEW.batch_id IS NOT OLD.batch_id
  OR NEW.item_id IS NOT OLD.item_id OR NEW.step_id IS NOT OLD.step_id
  OR NEW.attempt IS NOT OLD.attempt OR NEW.dispatched_at IS NOT OLD.dispatched_at
BEGIN
    SELECT RAISE(ABORT, 'dispatch identity is immutable');
END;

CREATE TRIGGER dispatches_exit_once
BEFORE UPDATE ON dispatches
WHEN OLD.finished_at IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'a dispatch exit is recorded once');
END;

-- Resource holds: never deleted; identity fixed; a quarantine generation,
-- once set, fixed; released is final and quarantine never reverts to held.
CREATE TRIGGER resource_holds_no_replace
BEFORE INSERT ON resource_holds
WHEN EXISTS (SELECT 1 FROM resource_holds WHERE hold_id = NEW.hold_id)
BEGIN
    SELECT RAISE(ABORT, 'resource holds are immutable');
END;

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

-- Quarantine generations: never deleted, replaced or decreased.
CREATE TRIGGER resource_gens_no_replace
BEFORE INSERT ON resource_gens
WHEN EXISTS (SELECT 1 FROM resource_gens WHERE resource = NEW.resource)
BEGIN
    SELECT RAISE(ABORT, 'quarantine generations are never replaced');
END;

CREATE TRIGGER resource_gens_no_delete
BEFORE DELETE ON resource_gens
BEGIN
    SELECT RAISE(ABORT, 'quarantine generations are never deleted');
END;

CREATE TRIGGER resource_gens_increase
BEFORE UPDATE ON resource_gens
WHEN NEW.resource IS NOT OLD.resource OR NEW.gen <= OLD.gen
BEGIN
    SELECT RAISE(ABORT, 'quarantine generations only increase');
END;

-- Advisories, lift claims and item events are insert-only.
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

CREATE TRIGGER item_events_no_replace
BEFORE INSERT ON item_events
WHEN EXISTS (SELECT 1 FROM item_events WHERE seq = NEW.seq)
BEGIN
    SELECT RAISE(ABORT, 'item events are never changed');
END;

CREATE TRIGGER item_events_no_change
BEFORE UPDATE ON item_events
BEGIN
    SELECT RAISE(ABORT, 'item events are never changed');
END;

CREATE TRIGGER item_events_no_delete
BEFORE DELETE ON item_events
BEGIN
    SELECT RAISE(ABORT, 'item events are never deleted');
END;
