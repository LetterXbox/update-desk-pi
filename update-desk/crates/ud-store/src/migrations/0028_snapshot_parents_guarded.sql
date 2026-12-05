-- Review P126-C1, C2. Two kinds of `INSERT OR REPLACE` could still replace
-- a row a click snapshot relies on: with recursive triggers off, REPLACE
-- deletes the conflicting row without firing its delete trigger.
--
-- C1: 0026's tables were rowid tables, so an explicitly supplied `rowid`
-- could collide where no declared key does. They are rebuilt `WITHOUT
-- ROWID`: the declared primary key is then the only row identity, and the
-- existing collision triggers cover it.
--
-- The migration runs inside one transaction with foreign keys on, so the
-- new tables are built beside the old ones, filled, and renamed into place
-- after the old ones are dropped (children first). A rename rewrites the
-- foreign keys that name the renamed table.

CREATE TABLE host_enrolments_v2 (
    host_id           TEXT NOT NULL,
    rev               INTEGER NOT NULL CHECK (rev >= 1),
    content_json      TEXT NOT NULL,
    content_sha256    TEXT NOT NULL CHECK (length(content_sha256) = 64),
    clock_offset_ms   INTEGER NOT NULL,
    first_observed_at TEXT NOT NULL,
    last_observed_at  TEXT NOT NULL CHECK (last_observed_at >= first_observed_at),
    PRIMARY KEY (host_id, rev)
) STRICT, WITHOUT ROWID;

CREATE TABLE click_batches_v2 (
    batch_id   TEXT PRIMARY KEY,
    click_id   TEXT NOT NULL UNIQUE,
    item_count INTEGER NOT NULL CHECK (item_count >= 1),
    created_at TEXT NOT NULL
) STRICT, WITHOUT ROWID;

CREATE TABLE click_items_v2 (
    batch_id          TEXT NOT NULL REFERENCES click_batches_v2(batch_id),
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
    installed_obs     INTEGER NOT NULL REFERENCES observations(seq),
    installed_version TEXT NOT NULL,
    upstream_obs      INTEGER NOT NULL REFERENCES observations(seq),
    upstream_version  TEXT NOT NULL,
    target_version    TEXT NOT NULL,
    wrapper_version   TEXT,
    wrapper_sha256    TEXT CHECK (wrapper_sha256 IS NULL OR length(wrapper_sha256) = 64),
    PRIMARY KEY (batch_id, item_id),
    UNIQUE (batch_id, ordinal),
    UNIQUE (batch_id, item_key),
    FOREIGN KEY (host_id, enrolment_rev) REFERENCES host_enrolments_v2(host_id, rev),
    CHECK ((transport = 'ssh') = (address IS NOT NULL AND port IS NOT NULL AND host_key IS NOT NULL)),
    CHECK (transport = 'ssh' OR (address IS NULL AND port IS NULL AND host_key IS NULL)),
    CHECK ((wrapper_version IS NULL) = (wrapper_sha256 IS NULL))
) STRICT, WITHOUT ROWID;

INSERT INTO host_enrolments_v2 SELECT host_id, rev, content_json, content_sha256,
    clock_offset_ms, first_observed_at, last_observed_at FROM host_enrolments;
INSERT INTO click_batches_v2 SELECT batch_id, click_id, item_count, created_at
    FROM click_batches;
INSERT INTO click_items_v2 SELECT batch_id, item_id, ordinal, item_key, host_id,
    enrolment_rev, transport, address, port, host_key, account, login_key_id, record_id,
    catalog_rev, card_sha256, installed_obs, installed_version, upstream_obs,
    upstream_version, target_version, wrapper_version, wrapper_sha256 FROM click_items;

-- Dropping a table drops its triggers and indexes.
DROP TABLE click_items;
DROP TABLE click_batches;
DROP TABLE host_enrolments;

ALTER TABLE host_enrolments_v2 RENAME TO host_enrolments;
ALTER TABLE click_batches_v2 RENAME TO click_batches;
ALTER TABLE click_items_v2 RENAME TO click_items;

CREATE INDEX click_items_by_host ON click_items(host_id, item_key);

-- 0026's triggers, unchanged.
CREATE TRIGGER host_enrolments_no_replace
BEFORE INSERT ON host_enrolments
WHEN EXISTS (SELECT 1 FROM host_enrolments WHERE host_id = NEW.host_id AND rev = NEW.rev)
BEGIN
    SELECT RAISE(ABORT, 'enrolment revisions are immutable');
END;

CREATE TRIGGER host_enrolments_next_rev
BEFORE INSERT ON host_enrolments
WHEN NEW.rev <> (SELECT coalesce(max(rev), 0) + 1 FROM host_enrolments WHERE host_id = NEW.host_id)
BEGIN
    SELECT RAISE(ABORT, 'enrolment revisions increase by one');
END;

CREATE TRIGGER host_enrolments_content_immutable
BEFORE UPDATE OF host_id, rev, content_json, content_sha256, first_observed_at ON host_enrolments
BEGIN
    SELECT RAISE(ABORT, 'enrolment revisions are immutable');
END;

CREATE TRIGGER host_enrolments_observed_forward
BEFORE UPDATE OF clock_offset_ms, last_observed_at ON host_enrolments
WHEN NEW.last_observed_at < OLD.last_observed_at
  OR OLD.rev < (SELECT max(rev) FROM host_enrolments WHERE host_id = OLD.host_id)
BEGIN
    SELECT RAISE(ABORT, 'only the latest enrolment revision is observed again');
END;

CREATE TRIGGER host_enrolments_no_delete
BEFORE DELETE ON host_enrolments
BEGIN
    SELECT RAISE(ABORT, 'enrolment revisions are never deleted');
END;

CREATE TRIGGER click_batches_no_replace
BEFORE INSERT ON click_batches
WHEN EXISTS (SELECT 1 FROM click_batches WHERE batch_id = NEW.batch_id OR click_id = NEW.click_id)
BEGIN
    SELECT RAISE(ABORT, 'click snapshots are immutable');
END;

CREATE TRIGGER click_batches_no_update
BEFORE UPDATE ON click_batches
BEGIN
    SELECT RAISE(ABORT, 'click snapshots are immutable');
END;

CREATE TRIGGER click_batches_no_delete
BEFORE DELETE ON click_batches
BEGIN
    SELECT RAISE(ABORT, 'click snapshots are never deleted');
END;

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

-- C2: the parents a snapshot names. Both have an `INTEGER PRIMARY KEY`
-- (the rowid itself), and both were guarded against UPDATE and DELETE but
-- not against a colliding INSERT, so `INSERT OR REPLACE` (or an UPSERT,
-- which the UPDATE guard already stops) could swap a revision's sources or
-- an observation's version under the same key. The store writes each once:
-- a catalog revision with the next number, an observation with an
-- assigned sequence. In a BEFORE INSERT trigger an unassigned key reads as
-- no existing row, so those inserts are unaffected.
CREATE TRIGGER catalog_revs_no_replace
BEFORE INSERT ON catalog_revs
WHEN EXISTS (SELECT 1 FROM catalog_revs WHERE rev = NEW.rev)
BEGIN
    SELECT RAISE(ABORT, 'catalog revisions are immutable');
END;

CREATE TRIGGER observations_no_replace
BEFORE INSERT ON observations
WHEN EXISTS (SELECT 1 FROM observations WHERE seq = NEW.seq)
BEGIN
    SELECT RAISE(ABORT, 'observations are append-only');
END;
