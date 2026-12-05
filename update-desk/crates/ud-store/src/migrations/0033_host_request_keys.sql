-- PLAN Task 27 Part B (DESIGN 14.4 §2).
--
-- Each host's root wrapper request key, by the secret-store slot that holds
-- it. The key itself is only in the secret store; this row names its slot,
-- so the key joins the redactor at every start. It is not part of the
-- host's settings or their hash. A row is never changed in place.
CREATE TABLE host_request_keys (
    host_id    TEXT PRIMARY KEY CHECK (length(host_id) BETWEEN 1 AND 63),
    slot       TEXT NOT NULL CHECK (slot GLOB 'cred-*' AND length(slot) = 37),
    backend    TEXT NOT NULL CHECK (backend IN ('private_file', 'keyring', 'memory')),
    store_id   TEXT NOT NULL,
    created_at TEXT NOT NULL
) STRICT;

CREATE TRIGGER host_request_keys_immutable
BEFORE UPDATE ON host_request_keys
BEGIN
    SELECT RAISE(ABORT, 'a host request key is never changed in place');
END;
