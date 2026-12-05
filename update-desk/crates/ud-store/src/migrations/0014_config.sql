-- Assistant configuration (DESIGN 6.4, 6.5; PLAN Task 14).
--
-- A configuration revision pairs a provider, base URL, model and at most
-- one credential version; the current configuration is the highest
-- revision. Credentials are versioned: rebinding a saved key to a new
-- destination adds a version naming the same slot. Revisions and
-- credential versions never change.

-- Each secret store this desk made, by backend, with its identity
-- (`ud-secrets` `StoreId`). Recorded right after the store is created and
-- before any key is put in it.
CREATE TABLE secret_stores (
    backend    TEXT PRIMARY KEY CHECK (backend IN ('private_file', 'keyring', 'memory')),
    store_id   TEXT NOT NULL,
    created_at TEXT NOT NULL
) STRICT;

CREATE TABLE credentials (
    credential_id  TEXT NOT NULL,
    version        INTEGER NOT NULL CHECK (version >= 1),
    slot           TEXT NOT NULL,
    backend        TEXT NOT NULL CHECK (backend IN ('private_file', 'keyring', 'memory')),
    store_id       TEXT NOT NULL,
    hint           TEXT,
    saved_at       TEXT NOT NULL,
    bound_provider TEXT NOT NULL,
    bound_origin   TEXT NOT NULL,
    PRIMARY KEY (credential_id, version)
) STRICT;

CREATE TABLE config_revisions (
    rev                INTEGER PRIMARY KEY CHECK (rev >= 1),
    provider_id        TEXT NOT NULL,
    canonical_base_url TEXT,
    origin             TEXT NOT NULL,
    model              TEXT NOT NULL,
    credential_id      TEXT,
    credential_version INTEGER,
    created_at         TEXT NOT NULL,
    created_by         TEXT NOT NULL,
    CHECK ((credential_id IS NULL) = (credential_version IS NULL)),
    FOREIGN KEY (credential_id, credential_version)
        REFERENCES credentials (credential_id, version)
) STRICT;

-- The credential journal (`ud-secrets` ops): each slot with the backend
-- and store instance it is in.
CREATE TABLE credential_ops (
    op_id       TEXT PRIMARY KEY,
    kind        TEXT NOT NULL CHECK (kind IN ('replace', 'delete')),
    new_slot    TEXT,
    new_backend TEXT,
    new_store   TEXT,
    old_slot    TEXT,
    old_backend TEXT,
    old_store   TEXT,
    state       TEXT NOT NULL
        CHECK (state IN ('writing', 'committed', 'deleting', 'done', 'abandoned')),
    created_at  TEXT NOT NULL,
    updated_at  TEXT NOT NULL,
    CHECK ((new_slot IS NULL) = (new_backend IS NULL) AND (new_slot IS NULL) = (new_store IS NULL)),
    CHECK ((old_slot IS NULL) = (old_backend IS NULL) AND (old_slot IS NULL) = (old_store IS NULL))
) STRICT;

CREATE TRIGGER secret_stores_immutable
BEFORE UPDATE ON secret_stores
BEGIN
    SELECT RAISE(ABORT, 'secret store identities are immutable');
END;

CREATE TRIGGER secret_stores_no_delete
BEFORE DELETE ON secret_stores
BEGIN
    SELECT RAISE(ABORT, 'secret store identities are never deleted');
END;

CREATE TRIGGER credentials_immutable
BEFORE UPDATE ON credentials
BEGIN
    SELECT RAISE(ABORT, 'credential versions are immutable');
END;

CREATE TRIGGER credentials_no_delete
BEFORE DELETE ON credentials
BEGIN
    SELECT RAISE(ABORT, 'credential versions are never deleted');
END;

CREATE TRIGGER config_revisions_immutable
BEFORE UPDATE ON config_revisions
BEGIN
    SELECT RAISE(ABORT, 'configuration revisions are immutable');
END;

CREATE TRIGGER config_revisions_no_delete
BEFORE DELETE ON config_revisions
BEGIN
    SELECT RAISE(ABORT, 'configuration revisions are never deleted');
END;

-- An op names its slots once; only its state moves.
CREATE TRIGGER credential_ops_slots_fixed
BEFORE UPDATE ON credential_ops
WHEN NEW.op_id IS NOT OLD.op_id OR NEW.kind IS NOT OLD.kind
    OR NEW.new_slot IS NOT OLD.new_slot OR NEW.new_backend IS NOT OLD.new_backend
    OR NEW.new_store IS NOT OLD.new_store OR NEW.old_slot IS NOT OLD.old_slot
    OR NEW.old_backend IS NOT OLD.old_backend OR NEW.old_store IS NOT OLD.old_store
BEGIN
    SELECT RAISE(ABORT, 'credential ops name their slots once');
END;

CREATE TRIGGER credential_ops_no_delete
BEFORE DELETE ON credential_ops
BEGIN
    SELECT RAISE(ABORT, 'credential ops are never deleted');
END;
