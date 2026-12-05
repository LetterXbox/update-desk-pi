-- Review P132-C5, C6 (PLAN Task 25).
--
-- C6: each checker run records the SHA-256 of the card it checked, in the
-- card's canonical form, so a record's row shows only an answer about the
-- card it has now: a rejected or unsaved owner edit is never shown as the
-- verdict of the unchanged card.
ALTER TABLE card_checks ADD COLUMN card_sha256 TEXT
    CHECK (card_sha256 IS NULL OR length(card_sha256) = 64);

CREATE INDEX card_checks_card ON card_checks(record_id, card_sha256, id);

-- The new column is fixed at the claim like the others.
DROP TRIGGER card_checks_finished_once;
CREATE TRIGGER card_checks_finished_once
BEFORE UPDATE ON card_checks
WHEN OLD.state <> 'running'
    OR NEW.id <> OLD.id OR NEW.host_id <> OLD.host_id OR NEW.record_id <> OLD.record_id
    OR NEW.item_key <> OLD.item_key OR NEW.origin <> OLD.origin
    OR NEW.session_id IS NOT OLD.session_id OR NEW.authored_by <> OLD.authored_by
    OR NEW.created_at <> OLD.created_at OR NEW.card_sha256 IS NOT OLD.card_sha256
BEGIN
    SELECT RAISE(ABORT, 'a finished checker run is immutable');
END;

-- C5: one running checker run per discovery session and item. A run
-- claimed more than 30 minutes ago and never finished no longer blocks a
-- claim (the store enforces the window; this index serves its query).
CREATE INDEX card_checks_running ON card_checks(session_id, item_key, state, created_at);
