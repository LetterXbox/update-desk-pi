-- PLAN Task 28 review P234, owner decision 50: the owner marks a host
-- whose user-level files root cannot confirm.
--
-- 1. `host_user_storage`: the owner's per-host setting *user files are on
--    network storage* (off when no row), written only by the owner's
--    settings route, behind the session and the CSRF guard. One row per
--    host; the last change wins.
--
-- 2. `click_item_storage`: the setting as the click saw it, one row per
--    snapshot item, written in the snapshot's own transaction and, like
--    the snapshot, never changed or removed. A change after the click
--    affects only later clicks. An item with no row (every snapshot
--    written before this revision) reads off: the strict side, a root
--    read required.
CREATE TABLE IF NOT EXISTS host_user_storage (
    host_id    TEXT NOT NULL PRIMARY KEY,
    on_network INTEGER NOT NULL CHECK (on_network IN (0, 1)),
    changed_at TEXT NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS click_item_storage (
    batch_id   TEXT NOT NULL,
    item_id    TEXT NOT NULL,
    on_network INTEGER NOT NULL CHECK (on_network IN (0, 1)),
    PRIMARY KEY (batch_id, item_id)
) STRICT, WITHOUT ROWID;

CREATE TRIGGER IF NOT EXISTS click_item_storage_no_update
BEFORE UPDATE ON click_item_storage
BEGIN
    SELECT RAISE(ABORT, 'click snapshot items are immutable');
END;

CREATE TRIGGER IF NOT EXISTS click_item_storage_no_delete
BEFORE DELETE ON click_item_storage
BEGIN
    SELECT RAISE(ABORT, 'click snapshot items are never deleted');
END;
