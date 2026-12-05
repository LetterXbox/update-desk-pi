-- PLAN Task 28b Part 2 Batch 1, review P298-C4 and C6 (owner decision 76):
-- a host's admission policy as numbered, immutable revisions, replacing
-- 0043's one mutable row.
--
-- 1. `host_admission_policy`: each revision of the owner's policy for a
--    host, written only by the owner's settings route: the explicit
--    declaration *This host runs without a root wrapper* (bound to the
--    host card's settings hash it was made under), the setting *Allow
--    user-level work without an admission check* (only with the
--    declaration), the content's SHA-256 and the change time. A host with
--    no revision is undeclared: a wrapper is expected. Rows are never
--    changed or removed, so a click's and a run's evidence can name the
--    revision that governed them.
--
-- 2. `click_item_policy`: the revision each snapshot item read, written in
--    the snapshot's transaction, beside 0043's `click_item_admission`, and
--    never changed or removed.
--
-- 3. 0043's `host_wrapperless` rows held no declaration, so none carries
--    over as an allowance (P298-C4: absence is no declaration); the table
--    is dropped. No deployed desk holds one (Batches 1 to 3 are not
--    deployable).
CREATE TABLE IF NOT EXISTS host_admission_policy (
    host_id              TEXT NOT NULL,
    rev                  INTEGER NOT NULL CHECK (rev >= 1),
    declared_wrapperless INTEGER NOT NULL CHECK (declared_wrapperless IN (0, 1)),
    allowed              INTEGER NOT NULL CHECK (allowed IN (0, 1)),
    settings_sha256      TEXT,
    content_sha256       TEXT NOT NULL,
    changed_at           TEXT NOT NULL,
    PRIMARY KEY (host_id, rev),
    CHECK (allowed = 0 OR declared_wrapperless = 1),
    CHECK ((declared_wrapperless = 1) = (settings_sha256 IS NOT NULL))
) STRICT, WITHOUT ROWID;

CREATE TRIGGER IF NOT EXISTS host_admission_policy_no_update
BEFORE UPDATE ON host_admission_policy
BEGIN
    SELECT RAISE(ABORT, 'admission policy revisions are immutable');
END;

CREATE TRIGGER IF NOT EXISTS host_admission_policy_no_delete
BEFORE DELETE ON host_admission_policy
BEGIN
    SELECT RAISE(ABORT, 'admission policy revisions are never deleted');
END;

CREATE TABLE IF NOT EXISTS click_item_policy (
    batch_id   TEXT NOT NULL,
    item_id    TEXT NOT NULL,
    policy_rev INTEGER,
    PRIMARY KEY (batch_id, item_id)
) STRICT, WITHOUT ROWID;

CREATE TRIGGER IF NOT EXISTS click_item_policy_no_update
BEFORE UPDATE ON click_item_policy
BEGIN
    SELECT RAISE(ABORT, 'click snapshot items are immutable');
END;

CREATE TRIGGER IF NOT EXISTS click_item_policy_no_delete
BEFORE DELETE ON click_item_policy
BEGIN
    SELECT RAISE(ABORT, 'click snapshot items are never deleted');
END;

DROP TABLE IF EXISTS host_wrapperless;
