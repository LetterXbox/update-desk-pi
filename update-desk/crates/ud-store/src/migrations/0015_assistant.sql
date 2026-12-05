-- The assistant's tool socket (DESIGN 7.4; PLAN Task 16).
--
-- Drafts are baskets the assistant proposes: the owner opens, reviews and
-- approves one like any other (Task 20). Creating one touches no plan or
-- batch.
CREATE TABLE drafts (
    id          INTEGER PRIMARY KEY,
    source      TEXT NOT NULL CHECK (source IN ('assistant')),
    catalog_rev INTEGER NOT NULL,
    items       TEXT NOT NULL,
    note        TEXT,
    created_at  TEXT NOT NULL
) STRICT;

-- Official release notes cached per record and version, read by the
-- assistant as untrusted data. Nothing writes them yet (PLAN Task 20).
CREATE TABLE release_notes (
    record_id  TEXT NOT NULL,
    version    TEXT NOT NULL,
    url        TEXT NOT NULL,
    body       TEXT NOT NULL,
    fetched_at TEXT NOT NULL,
    PRIMARY KEY (record_id, version)
) STRICT;

-- The launch a supervised batch is delegated to (DESIGN 5.3). Written by
-- PLAN Task 21; until then no batch is delegated.
CREATE TABLE batch_delegations (
    batch_id   TEXT PRIMARY KEY,
    launch_id  TEXT NOT NULL,
    bound_at   TEXT NOT NULL,
    revoked_at TEXT
) STRICT;
