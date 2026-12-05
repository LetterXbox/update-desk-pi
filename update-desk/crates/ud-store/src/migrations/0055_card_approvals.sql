-- PLAN Task 33 Batch 6 (DESIGN 15.2.3; 2.1, Command approval): the owner's
-- one-time approvals on a card, each bound to the record the desk showed,
-- its card digest, the host's enrolment revision, the account and the
-- exact approved inputs. A row changes only to record its withdrawal, and
-- one live approval is kept per record and kind.
CREATE TABLE IF NOT EXISTS card_approvals (
    approval_id   INTEGER PRIMARY KEY,
    record_id     TEXT NOT NULL,
    card_sha256   TEXT NOT NULL CHECK (length(card_sha256) = 64),
    host_id       TEXT NOT NULL,
    enrolment_rev INTEGER NOT NULL,
    account       TEXT NOT NULL,
    kind          TEXT NOT NULL CHECK (kind IN ('origin', 'command')),
    inputs_json   TEXT NOT NULL,
    digest        TEXT NOT NULL CHECK (length(digest) = 64),
    approved_at   TEXT NOT NULL,
    withdrawn_at  TEXT
);
CREATE UNIQUE INDEX IF NOT EXISTS card_approvals_live ON card_approvals(record_id, kind)
    WHERE withdrawn_at IS NULL;
CREATE TRIGGER IF NOT EXISTS card_approvals_only_withdrawn BEFORE UPDATE ON card_approvals
    WHEN OLD.withdrawn_at IS NOT NULL OR NEW.withdrawn_at IS NULL
      OR NEW.approval_id IS NOT OLD.approval_id OR NEW.record_id IS NOT OLD.record_id
      OR NEW.card_sha256 IS NOT OLD.card_sha256 OR NEW.host_id IS NOT OLD.host_id
      OR NEW.enrolment_rev IS NOT OLD.enrolment_rev OR NEW.account IS NOT OLD.account
      OR NEW.kind IS NOT OLD.kind OR NEW.inputs_json IS NOT OLD.inputs_json
      OR NEW.digest IS NOT OLD.digest OR NEW.approved_at IS NOT OLD.approved_at
BEGIN
    SELECT RAISE(ABORT, 'an approval changes only to record its withdrawal');
END;
CREATE TRIGGER IF NOT EXISTS card_approvals_kept BEFORE DELETE ON card_approvals
BEGIN
    SELECT RAISE(ABORT, 'an approval is kept');
END;
