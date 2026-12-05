-- DESIGN 2.1 item 13 (reviews P409, P410): a host removed, or whose
-- destination changed, loses its request key binding; the next bundle
-- makes a fresh key. The retired binding is kept here for audit, never
-- changed, removed or replaced. The step run after this migration retires
-- the bindings, ends the open discovery sessions, resets the
-- network-storage setting and turns discovery off for every host whose
-- card history holds a move or a revision this build cannot read.
CREATE TABLE IF NOT EXISTS host_request_key_retirements (
    host_id    TEXT NOT NULL,
    slot       TEXT NOT NULL PRIMARY KEY,
    backend    TEXT NOT NULL,
    store_id   TEXT NOT NULL,
    created_at TEXT NOT NULL,
    retired_at TEXT NOT NULL
) STRICT, WITHOUT ROWID;

CREATE TRIGGER IF NOT EXISTS host_request_key_retirements_no_update
BEFORE UPDATE ON host_request_key_retirements
BEGIN
    SELECT RAISE(ABORT, 'a retired request key is never changed');
END;

CREATE TRIGGER IF NOT EXISTS host_request_key_retirements_no_delete
BEFORE DELETE ON host_request_key_retirements
BEGIN
    SELECT RAISE(ABORT, 'a retired request key is never removed');
END;

CREATE TRIGGER IF NOT EXISTS host_request_key_retirements_no_replace
BEFORE INSERT ON host_request_key_retirements
WHEN EXISTS (SELECT 1 FROM host_request_key_retirements WHERE slot = NEW.slot)
BEGIN
    SELECT RAISE(ABORT, 'a retired request key is never replaced');
END;
