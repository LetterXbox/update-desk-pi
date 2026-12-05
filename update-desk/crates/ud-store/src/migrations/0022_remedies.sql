-- Remedies (DESIGN 5.3 point 9; PLAN Task 21 part 2).
--
-- A remedy the assistant proposes with a `needs_decision` report is an
-- unsaved suggestion for the item's record, with the item it remedies and
-- the resource keys that item froze (its own and inherited), taken from
-- the snapshot. `remedy_obligations` holds, once the owner accepts it, one
-- open obligation per key: every later item for the record inherits it
-- until an item whose snapshot froze its id verifies `verified_installed`.
ALTER TABLE suggestions ADD COLUMN remedy_batch TEXT;
ALTER TABLE suggestions ADD COLUMN remedy_item TEXT;
ALTER TABLE suggestions ADD COLUMN remedy_obligations TEXT;

CREATE TABLE remedy_obligations (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    remedy_id    TEXT NOT NULL,
    record_id    TEXT NOT NULL,
    resource     TEXT NOT NULL,
    source_batch TEXT NOT NULL,
    source_item  TEXT NOT NULL,
    added_at     TEXT NOT NULL,
    cleared_by   TEXT,
    cleared_at   TEXT,
    CHECK ((cleared_by IS NULL) = (cleared_at IS NULL))
) STRICT;
CREATE INDEX remedy_obligations_open ON remedy_obligations(record_id)
    WHERE cleared_by IS NULL;

CREATE TRIGGER remedy_obligations_no_replace
BEFORE INSERT ON remedy_obligations
WHEN EXISTS (SELECT 1 FROM remedy_obligations WHERE id = NEW.id)
BEGIN
    SELECT RAISE(ABORT, 'remedy obligations are immutable');
END;

CREATE TRIGGER remedy_obligations_no_delete
BEFORE DELETE ON remedy_obligations
BEGIN
    SELECT RAISE(ABORT, 'remedy obligations are never deleted');
END;

-- Identity is fixed and an obligation is cleared once.
CREATE TRIGGER remedy_obligations_cleared_once
BEFORE UPDATE ON remedy_obligations
WHEN NEW.id IS NOT OLD.id OR NEW.remedy_id IS NOT OLD.remedy_id
  OR NEW.record_id IS NOT OLD.record_id OR NEW.resource IS NOT OLD.resource
  OR NEW.source_batch IS NOT OLD.source_batch OR NEW.source_item IS NOT OLD.source_item
  OR NEW.added_at IS NOT OLD.added_at OR OLD.cleared_by IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'a remedy obligation is cleared once');
END;
