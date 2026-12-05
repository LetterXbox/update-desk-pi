-- Release notes are kept per source (PLAN Task 20; review P61-C2): a
-- record whose release text comes from another repository, or no longer
-- from one, must not be served the old source's notes. Rows cached before
-- this have no source that can be trusted, so they are dropped on purpose:
-- the cache is rebuilt by the next successful check (review P62-C1).
DROP TABLE release_notes;

CREATE TABLE release_notes (
    record_id  TEXT NOT NULL,
    -- `github:<owner>/<repo>` (`UpstreamAdapter::notes_source`).
    source     TEXT NOT NULL,
    version    TEXT NOT NULL,
    url        TEXT NOT NULL,
    body       TEXT NOT NULL,
    fetched_at TEXT NOT NULL,
    PRIMARY KEY (record_id, source, version)
) STRICT;
