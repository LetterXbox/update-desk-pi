-- ud-migration: foreign-keys-off
CREATE TABLE system_vectors (
    seq           INTEGER PRIMARY KEY,
    host_id       TEXT NOT NULL,
    enrolment_rev INTEGER NOT NULL,
    observed_at   TEXT NOT NULL,
    vector_json   TEXT CHECK (vector_json IS NULL OR json_valid(vector_json)),
    reason        TEXT CHECK (reason IS NULL OR length(reason) BETWEEN 1 AND 400),
    FOREIGN KEY (host_id, enrolment_rev) REFERENCES host_enrolments(host_id, rev),
    CHECK ((vector_json IS NULL) = (reason IS NOT NULL))
) STRICT;

CREATE INDEX system_vectors_host ON system_vectors(host_id, seq);

CREATE TRIGGER system_vectors_no_replace
BEFORE INSERT ON system_vectors
WHEN EXISTS (SELECT 1 FROM system_vectors WHERE seq = NEW.seq)
BEGIN
    SELECT RAISE(ABORT, 'vectors are append-only');
END;

CREATE TRIGGER system_vectors_no_update
BEFORE UPDATE ON system_vectors
BEGIN
    SELECT RAISE(ABORT, 'vectors are append-only');
END;

CREATE TRIGGER system_vectors_no_delete
BEFORE DELETE ON system_vectors
BEGIN
    SELECT RAISE(ABORT, 'vectors are append-only');
END;

-- SQLite cannot change a column's constraint: `click_items` is rebuilt
-- with its rows, index and triggers.
CREATE TABLE click_items_v2 (
    batch_id          TEXT NOT NULL REFERENCES click_batches(batch_id),
    item_id           TEXT NOT NULL,
    ordinal           INTEGER NOT NULL CHECK (ordinal >= 0),
    item_key          TEXT NOT NULL,
    host_id           TEXT NOT NULL,
    enrolment_rev     INTEGER NOT NULL,
    transport         TEXT NOT NULL CHECK (transport IN ('local', 'ssh')),
    address           TEXT,
    port              INTEGER CHECK (port BETWEEN 1 AND 65535),
    host_key          TEXT,
    account           TEXT NOT NULL,
    login_key_id      TEXT NOT NULL,
    record_id         TEXT NOT NULL,
    catalog_rev       INTEGER NOT NULL REFERENCES catalog_revs(rev),
    card_sha256       TEXT NOT NULL CHECK (length(card_sha256) = 64),
    installed_obs     INTEGER REFERENCES observations(seq),
    installed_version TEXT NOT NULL,
    upstream_obs      INTEGER REFERENCES observations(seq),
    upstream_version  TEXT NOT NULL,
    target_version    TEXT NOT NULL,
    wrapper_version   TEXT,
    wrapper_sha256    TEXT CHECK (wrapper_sha256 IS NULL OR length(wrapper_sha256) = 64),
    kind              TEXT NOT NULL DEFAULT 'record' CHECK (kind IN ('record', 'system')),
    PRIMARY KEY (batch_id, item_id),
    UNIQUE (batch_id, ordinal),
    UNIQUE (batch_id, item_key),
    FOREIGN KEY (host_id, enrolment_rev) REFERENCES host_enrolments(host_id, rev),
    CHECK ((transport = 'ssh') = (address IS NOT NULL AND port IS NOT NULL AND host_key IS NOT NULL)),
    CHECK (transport = 'ssh' OR (address IS NULL AND port IS NULL AND host_key IS NULL)),
    CHECK ((wrapper_version IS NULL) = (wrapper_sha256 IS NULL)),
    CHECK ((kind = 'record') = (installed_obs IS NOT NULL AND upstream_obs IS NOT NULL)),
    CHECK (kind = 'record' OR (installed_obs IS NULL AND upstream_obs IS NULL))
) STRICT, WITHOUT ROWID;

INSERT INTO click_items_v2(batch_id, item_id, ordinal, item_key, host_id, enrolment_rev,
        transport, address, port, host_key, account, login_key_id, record_id, catalog_rev,
        card_sha256, installed_obs, installed_version, upstream_obs, upstream_version,
        target_version, wrapper_version, wrapper_sha256, kind)
    SELECT batch_id, item_id, ordinal, item_key, host_id, enrolment_rev, transport, address,
        port, host_key, account, login_key_id, record_id, catalog_rev, card_sha256,
        installed_obs, installed_version, upstream_obs, upstream_version, target_version,
        wrapper_version, wrapper_sha256, 'record'
    FROM click_items;

DROP TABLE click_items;
ALTER TABLE click_items_v2 RENAME TO click_items;

CREATE INDEX click_items_by_host ON click_items(host_id, item_key);

CREATE TRIGGER click_items_no_replace
BEFORE INSERT ON click_items
WHEN EXISTS (SELECT 1 FROM click_items WHERE batch_id = NEW.batch_id
             AND (item_id = NEW.item_id OR ordinal = NEW.ordinal OR item_key = NEW.item_key))
BEGIN
    SELECT RAISE(ABORT, 'click snapshot items are immutable');
END;

CREATE TRIGGER click_items_sealed
BEFORE INSERT ON click_items
WHEN NEW.ordinal >= (SELECT item_count FROM click_batches WHERE batch_id = NEW.batch_id)
BEGIN
    SELECT RAISE(ABORT, 'a click snapshot is sealed once its items are written');
END;

CREATE TRIGGER click_items_no_update
BEFORE UPDATE ON click_items
BEGIN
    SELECT RAISE(ABORT, 'click snapshot items are immutable');
END;

CREATE TRIGGER click_items_no_delete
BEFORE DELETE ON click_items
BEGIN
    SELECT RAISE(ABORT, 'click snapshot items are never deleted');
END;

CREATE TABLE click_item_system (
    batch_id      TEXT NOT NULL,
    item_id       TEXT NOT NULL,
    vector_seq    INTEGER NOT NULL REFERENCES system_vectors(seq),
    selected_json TEXT NOT NULL CHECK (json_valid(selected_json)),
    excluded_json TEXT NOT NULL CHECK (json_valid(excluded_json)),
    restart_json  TEXT NOT NULL CHECK (json_valid(restart_json)),
    tracked_json  TEXT NOT NULL CHECK (json_valid(tracked_json)),
    PRIMARY KEY (batch_id, item_id),
    FOREIGN KEY (batch_id, item_id) REFERENCES click_items(batch_id, item_id)
) STRICT, WITHOUT ROWID;

CREATE TRIGGER click_item_system_no_update
BEFORE UPDATE ON click_item_system
BEGIN
    SELECT RAISE(ABORT, 'click snapshot items are immutable');
END;

CREATE TRIGGER click_item_system_no_delete
BEFORE DELETE ON click_item_system
BEGIN
    SELECT RAISE(ABORT, 'click snapshot items are never deleted');
END;
