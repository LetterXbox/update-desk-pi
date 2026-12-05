-- PLAN Task 24b (DESIGN 14.1, 14.4). New tables only: the version-1
-- batches keep theirs.

-- A host's enrolment revisions. Each row is one revision of the content
-- that decides whether a click may proceed (destination, host key,
-- accounts, exploration roots, capability), as canonical JSON with its
-- SHA-256. A re-check that finds the same content updates only the latest
-- revision's observation (clock offset and time); anything else is a new
-- revision, numbered from 1 per host without gaps.
CREATE TABLE host_enrolments (
    host_id           TEXT NOT NULL,
    rev               INTEGER NOT NULL CHECK (rev >= 1),
    content_json      TEXT NOT NULL,
    content_sha256    TEXT NOT NULL CHECK (length(content_sha256) = 64),
    clock_offset_ms   INTEGER NOT NULL,
    first_observed_at TEXT NOT NULL,
    last_observed_at  TEXT NOT NULL CHECK (last_observed_at >= first_observed_at),
    PRIMARY KEY (host_id, rev)
) STRICT;

-- Review P16-C1's pattern: `INSERT OR REPLACE` deletes the conflicting row
-- without firing a delete trigger, so a colliding insert is refused first.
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

-- Only the latest revision is observed again, and never backwards.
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

-- The click snapshot (DESIGN 14.1 item 5): one batch per click, and its
-- items, immutable once written. `item_count` seals the batch: once that
-- many items exist, no item can be added.
CREATE TABLE click_batches (
    batch_id   TEXT PRIMARY KEY,
    click_id   TEXT NOT NULL UNIQUE,
    item_count INTEGER NOT NULL CHECK (item_count >= 1),
    created_at TEXT NOT NULL
) STRICT;

CREATE TABLE click_items (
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
    FOREIGN KEY (host_id, enrolment_rev) REFERENCES host_enrolments(host_id, rev),
    CHECK ((transport = 'ssh') = (address IS NOT NULL AND port IS NOT NULL AND host_key IS NOT NULL)),
    CHECK (transport = 'ssh' OR (address IS NULL AND port IS NULL AND host_key IS NULL)),
    CHECK ((wrapper_version IS NULL) = (wrapper_sha256 IS NULL))
) STRICT;
CREATE INDEX click_items_by_host ON click_items(host_id, item_key);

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
