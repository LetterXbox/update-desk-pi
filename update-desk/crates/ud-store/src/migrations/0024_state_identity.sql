-- The state directory's identity, adoption and restore (DESIGN 5.7). The
-- identity itself is the meta row `root_identity`, written with this
-- migration in the same transaction; `needs_adoption` marks a product
-- backup. Events are append-only.
CREATE TABLE state_events (
    seq      INTEGER PRIMARY KEY AUTOINCREMENT,
    kind     TEXT NOT NULL CHECK (kind IN ('enrolled', 'adopted', 'restored')),
    at       TEXT NOT NULL,
    recorded TEXT,
    current  TEXT NOT NULL
) STRICT;

CREATE TRIGGER state_events_no_change
BEFORE UPDATE ON state_events
BEGIN
    SELECT RAISE(ABORT, 'state events are never changed');
END;

CREATE TRIGGER state_events_no_delete
BEFORE DELETE ON state_events
BEGIN
    SELECT RAISE(ABORT, 'state events are never deleted');
END;

-- Why a hold is quarantined, when it is not an interrupted step's.
ALTER TABLE resource_holds ADD COLUMN reason TEXT;
