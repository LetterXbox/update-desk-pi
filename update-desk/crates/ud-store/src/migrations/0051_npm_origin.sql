-- PLAN Task 33 Batch 5 (DESIGN 15.2.2): an account npm item's origin as
-- its click froze it (JSON, `ud_core::npm_origin::NpmOrigin`), one row per
-- snapshot item that has one, written in the snapshot's own transaction
-- and, like the snapshot, never changed or removed. No row: none frozen.
CREATE TABLE IF NOT EXISTS click_item_npm_origin (
    batch_id    TEXT NOT NULL,
    item_id     TEXT NOT NULL,
    origin_json TEXT NOT NULL CHECK (json_valid(origin_json)),
    PRIMARY KEY (batch_id, item_id)
) STRICT, WITHOUT ROWID;

CREATE TRIGGER IF NOT EXISTS click_item_npm_origin_no_update
BEFORE UPDATE ON click_item_npm_origin
BEGIN
    SELECT RAISE(ABORT, 'click snapshot items are immutable');
END;

CREATE TRIGGER IF NOT EXISTS click_item_npm_origin_no_delete
BEFORE DELETE ON click_item_npm_origin
BEGIN
    SELECT RAISE(ABORT, 'click snapshot items are never deleted');
END;
