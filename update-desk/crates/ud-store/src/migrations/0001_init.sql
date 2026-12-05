-- Update Desk store, schema 1 (DESIGN 3.2, 3.4, 3.5).

CREATE TABLE meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
) STRICT;

-- Immutable catalog revisions; `sources` is CatalogSources as JSON.
CREATE TABLE catalog_revs (
    rev        INTEGER PRIMARY KEY,
    created_at TEXT NOT NULL,
    actor      TEXT NOT NULL,
    sources    TEXT NOT NULL
) STRICT;

-- Per catalog revision, each record's probe revision per axis. A probe
-- revision changes only when the probe spec hash changes.
CREATE TABLE record_probes (
    catalog_rev INTEGER NOT NULL REFERENCES catalog_revs(rev),
    record_id   TEXT NOT NULL,
    axis        TEXT NOT NULL,
    probe_rev   INTEGER NOT NULL,
    probe_hash  TEXT NOT NULL,
    PRIMARY KEY (catalog_rev, record_id, axis)
) STRICT;
CREATE INDEX record_probes_by_record ON record_probes(record_id, axis, catalog_rev);

-- Immutable scope revisions; `records` is a JSON object id -> bool.
CREATE TABLE scope_revs (
    rev        INTEGER PRIMARY KEY,
    created_at TEXT NOT NULL,
    actor      TEXT NOT NULL,
    records    TEXT NOT NULL
) STRICT;

-- Immutable schedule revisions; `spec` is NULL when unset.
CREATE TABLE schedule_revs (
    rev        INTEGER PRIMARY KEY,
    created_at TEXT NOT NULL,
    actor      TEXT NOT NULL,
    spec       TEXT
) STRICT;

-- One row per started check. check_id doubles as started_seq: a single
-- SQLite sequence assigned when the check starts.
CREATE TABLE checks (
    check_id    INTEGER PRIMARY KEY AUTOINCREMENT,
    started_at  TEXT NOT NULL,
    origin      TEXT NOT NULL,
    scope       TEXT NOT NULL,
    catalog_rev INTEGER NOT NULL REFERENCES catalog_revs(rev),
    scope_rev   INTEGER NOT NULL REFERENCES scope_revs(rev),
    finished_at TEXT
) STRICT;

-- Append-only evidence.
CREATE TABLE observations (
    seq            INTEGER PRIMARY KEY AUTOINCREMENT,
    check_id       INTEGER NOT NULL REFERENCES checks(check_id),
    record_id      TEXT NOT NULL,
    axis           TEXT NOT NULL,
    catalog_rev    INTEGER NOT NULL,
    probe_rev      INTEGER NOT NULL,
    scope_rev      INTEGER NOT NULL,
    started_seq    INTEGER NOT NULL,
    started_at     TEXT NOT NULL,
    finished_at    TEXT NOT NULL,
    origin         TEXT NOT NULL,
    adapter        TEXT NOT NULL,
    target         TEXT NOT NULL,
    state          TEXT NOT NULL,
    parsed_version TEXT,
    observed_path  TEXT,
    extra_json     TEXT,
    error_class    TEXT,
    raw_sha256     TEXT
) STRICT;
CREATE INDEX observations_publish ON observations(record_id, axis, probe_rev, started_seq);

CREATE TRIGGER observations_no_update BEFORE UPDATE ON observations
BEGIN SELECT RAISE(ABORT, 'observations are append-only'); END;
CREATE TRIGGER observations_no_delete BEFORE DELETE ON observations
BEGIN SELECT RAISE(ABORT, 'observations are append-only'); END;

-- Revisions are immutable too.
CREATE TRIGGER catalog_revs_no_update BEFORE UPDATE ON catalog_revs
BEGIN SELECT RAISE(ABORT, 'catalog revisions are immutable'); END;
CREATE TRIGGER catalog_revs_no_delete BEFORE DELETE ON catalog_revs
BEGIN SELECT RAISE(ABORT, 'catalog revisions are immutable'); END;
CREATE TRIGGER scope_revs_no_update BEFORE UPDATE ON scope_revs
BEGIN SELECT RAISE(ABORT, 'scope revisions are immutable'); END;
CREATE TRIGGER scope_revs_no_delete BEFORE DELETE ON scope_revs
BEGIN SELECT RAISE(ABORT, 'scope revisions are immutable'); END;
CREATE TRIGGER schedule_revs_no_update BEFORE UPDATE ON schedule_revs
BEGIN SELECT RAISE(ABORT, 'schedule revisions are immutable'); END;
CREATE TRIGGER schedule_revs_no_delete BEFORE DELETE ON schedule_revs
BEGIN SELECT RAISE(ABORT, 'schedule revisions are immutable'); END;
