-- Review P134-C4 (PLAN Task 25).
--
-- A host's transport and trust settings as the catalog states them (its
-- destination, login account, port and identity), as one SHA-256, kept with
-- each enrolment revision and with each checker run. A run's answer holds
-- only while the host's current settings hash and enrolment revision are
-- the ones it ran under; acquisition refuses a host whose settings changed
-- since it was enrolled.
ALTER TABLE host_enrolments ADD COLUMN settings_sha256 TEXT
    CHECK (settings_sha256 IS NULL OR length(settings_sha256) = 64);

CREATE TRIGGER host_enrolments_settings_immutable
BEFORE UPDATE OF settings_sha256 ON host_enrolments
BEGIN
    SELECT RAISE(ABORT, 'enrolment revisions are immutable');
END;

ALTER TABLE card_checks ADD COLUMN settings_sha256 TEXT
    CHECK (settings_sha256 IS NULL OR length(settings_sha256) = 64);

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
    OR NEW.settings_sha256 IS NOT OLD.settings_sha256
BEGIN
    SELECT RAISE(ABORT, 'a finished or abandoned checker run is immutable');
END;
