-- Review P18-C1: an `INSERT OR REPLACE` with a new hold id still collides
-- with the active-resource unique index and silently deletes the active
-- (possibly quarantined) hold. Refuse an active insert while the resource
-- has an active hold, as well as a colliding hold id. Legitimate claims
-- insert only after checking that no active hold exists.
DROP TRIGGER resource_holds_no_replace;

CREATE TRIGGER resource_holds_no_replace
BEFORE INSERT ON resource_holds
WHEN EXISTS (SELECT 1 FROM resource_holds
             WHERE hold_id = NEW.hold_id
                OR (resource = NEW.resource AND state IN ('held', 'quarantined')
                    AND NEW.state IN ('held', 'quarantined')))
BEGIN
    SELECT RAISE(ABORT, 'resource holds are immutable');
END;
