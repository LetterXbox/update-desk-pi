-- Review P133-C4, C5 (PLAN Task 25).
--
-- C4: a run claimed more than 30 minutes ago and never finished is marked
-- abandoned, durably, when its item's next run is claimed; it can no
-- longer be finished, and it counts toward the item's three attempts in
-- the session. The card each run checks is kept, so an item whose last
-- attempt was abandoned still keeps its draft.
--
-- C5: each run records the host's enrolment revision (destination,
-- accounts, host key and capability), so a row shows an answer only for
-- the host settings it was checked under.
ALTER TABLE card_checks ADD COLUMN abandoned_at TEXT;
ALTER TABLE card_checks ADD COLUMN card TEXT;
ALTER TABLE card_checks ADD COLUMN enrolment_rev INTEGER;

DROP TRIGGER card_checks_finished_once;
CREATE TRIGGER card_checks_finished_once
BEFORE UPDATE ON card_checks
WHEN OLD.state <> 'running' OR OLD.abandoned_at IS NOT NULL
    OR (NEW.abandoned_at IS NOT NULL AND NEW.state <> 'running')
    OR NEW.id <> OLD.id OR NEW.host_id <> OLD.host_id OR NEW.record_id <> OLD.record_id
    OR NEW.item_key <> OLD.item_key OR NEW.origin <> OLD.origin
    OR NEW.session_id IS NOT OLD.session_id OR NEW.authored_by <> OLD.authored_by
    OR NEW.created_at <> OLD.created_at OR NEW.card_sha256 IS NOT OLD.card_sha256
    OR NEW.card IS NOT OLD.card OR NEW.enrolment_rev IS NOT OLD.enrolment_rev
BEGIN
    SELECT RAISE(ABORT, 'a finished or abandoned checker run is immutable');
END;
