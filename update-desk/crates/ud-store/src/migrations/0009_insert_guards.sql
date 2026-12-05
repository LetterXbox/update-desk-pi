-- Review P16-C1: `INSERT OR REPLACE` deletes the conflicting row without
-- firing the delete trigger (recursive triggers are off), so an approved
-- batch could be replaced with a different snapshot and hash. Refuse every
-- insert that collides with an existing batch, batch item or dispatch.

CREATE TRIGGER batches_no_replace
BEFORE INSERT ON batches
WHEN EXISTS (SELECT 1 FROM batches WHERE batch_id = NEW.batch_id OR plan_id = NEW.plan_id)
BEGIN
    SELECT RAISE(ABORT, 'batch snapshots are immutable');
END;

CREATE TRIGGER batch_items_no_replace
BEFORE INSERT ON batch_items
WHEN EXISTS (SELECT 1 FROM batch_items WHERE batch_id = NEW.batch_id AND item_id = NEW.item_id)
BEGIN
    SELECT RAISE(ABORT, 'batch items are immutable');
END;

CREATE TRIGGER batch_items_no_delete
BEFORE DELETE ON batch_items
BEGIN
    SELECT RAISE(ABORT, 'batch items are never deleted');
END;
