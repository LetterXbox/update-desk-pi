-- DESIGN 15.2.3: an approval lapses for good with
-- the card it was given on. A catalog revision that changes the record's
-- card, or removes the record, withdraws its live approvals in the same
-- transaction and records why (`lapsed`); restoring the same card later
-- brings none back. A click freezes the approval of its card's command
-- check beside the item, as it freezes the origin's. Every approval live
-- when this runs is withdrawn: none was bound this way, so none stays
-- valid, and the clicks that rest on one lapse with it.
CREATE TABLE card_approvals_0059 (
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
    withdrawn_at  TEXT,
    lapsed        TEXT CHECK (lapsed IS NULL OR withdrawn_at IS NOT NULL)
);
INSERT INTO card_approvals_0059(approval_id, record_id, card_sha256, host_id, enrolment_rev,
                                account, kind, inputs_json, digest, approved_at, withdrawn_at,
                                lapsed)
    SELECT approval_id, record_id, card_sha256, host_id, enrolment_rev, account, kind,
           inputs_json, digest, approved_at,
           COALESCE(withdrawn_at, strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
           CASE WHEN withdrawn_at IS NULL
                THEN 'approvals given before this desk bound them to their card''s revision lapsed'
           END
    FROM card_approvals;
DROP TABLE card_approvals;
ALTER TABLE card_approvals_0059 RENAME TO card_approvals;
CREATE UNIQUE INDEX IF NOT EXISTS card_approvals_live ON card_approvals(record_id, kind)
    WHERE withdrawn_at IS NULL;
CREATE TRIGGER IF NOT EXISTS card_approvals_only_withdrawn BEFORE UPDATE ON card_approvals
    WHEN OLD.withdrawn_at IS NOT NULL OR NEW.withdrawn_at IS NULL OR OLD.lapsed IS NOT NULL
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

CREATE TABLE IF NOT EXISTS click_item_command_approval (
    batch_id    TEXT NOT NULL,
    item_id     TEXT NOT NULL,
    approval_id INTEGER NOT NULL,
    digest      TEXT NOT NULL CHECK (length(digest) = 64),
    PRIMARY KEY (batch_id, item_id)
) STRICT, WITHOUT ROWID;

CREATE TRIGGER IF NOT EXISTS click_item_command_approval_no_update
BEFORE UPDATE ON click_item_command_approval
BEGIN
    SELECT RAISE(ABORT, 'click snapshot items are immutable');
END;

CREATE TRIGGER IF NOT EXISTS click_item_command_approval_no_delete
BEFORE DELETE ON click_item_command_approval
BEGIN
    SELECT RAISE(ABORT, 'click snapshot items are never deleted');
END;
