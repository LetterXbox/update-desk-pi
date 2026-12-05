-- PLAN Task 28b Part 2 Batch 1, owner decision 76 (review P297): the
-- owner's per-host exception to decision 69 for a host configured without
-- a root wrapper.
--
-- 1. `host_wrapperless`: the owner's setting *Allow user-level work
--    without an admission check* (off when no row), written only by the
--    owner's settings route, behind the session, the CSRF guard and a
--    recent password. It may be turned on only while the host has no
--    request key and no record that observed a wrapper. One row per host;
--    the last change wins.
--
-- 2. `click_item_admission`: the setting and the host's wrapper mode as
--    the click saw them, one row per snapshot item, written in the
--    snapshot's own transaction and, like the snapshot, never changed or
--    removed. Enabling the setting later authorizes no earlier click. An
--    item with no row (every snapshot written before this revision) reads
--    off, with a wrapper expected: the strict side.
CREATE TABLE IF NOT EXISTS host_wrapperless (
    host_id    TEXT NOT NULL PRIMARY KEY,
    allowed    INTEGER NOT NULL CHECK (allowed IN (0, 1)),
    changed_at TEXT NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS click_item_admission (
    batch_id TEXT NOT NULL,
    item_id  TEXT NOT NULL,
    allowed  INTEGER NOT NULL CHECK (allowed IN (0, 1)),
    mode     TEXT NOT NULL CHECK (mode IN ('wrapperless', 'wrapper_expected')),
    PRIMARY KEY (batch_id, item_id)
) STRICT, WITHOUT ROWID;

CREATE TRIGGER IF NOT EXISTS click_item_admission_no_update
BEFORE UPDATE ON click_item_admission
BEGIN
    SELECT RAISE(ABORT, 'click snapshot items are immutable');
END;

CREATE TRIGGER IF NOT EXISTS click_item_admission_no_delete
BEFORE DELETE ON click_item_admission
BEGIN
    SELECT RAISE(ABORT, 'click snapshot items are never deleted');
END;
