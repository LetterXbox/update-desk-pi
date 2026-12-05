-- DESIGN 7.8 and 14.2 step 4 (eval 7): a record's `about` URLs are listed
-- as `record`, for documentation only, and link no assistant card's
-- upstream; `extracted` and `owner` link. Rows listed before cannot show
-- whether the owner added them or a record named them: the step run
-- after this migration makes every `owner` row whose URL a record's
-- `about` names, in any catalog revision, a `record` row.
CREATE TABLE discovery_resources_0061 (
    id       INTEGER PRIMARY KEY AUTOINCREMENT,
    session  INTEGER NOT NULL REFERENCES discovery_sessions (id) ON DELETE CASCADE,
    url      TEXT NOT NULL,
    source   TEXT NOT NULL CHECK (source IN ('extracted', 'upstream', 'owner', 'record')),
    added_at TEXT NOT NULL,
    UNIQUE (session, url)
) STRICT;
INSERT INTO discovery_resources_0061 (id, session, url, source, added_at)
    SELECT id, session, url, source, added_at FROM discovery_resources;
DROP TABLE discovery_resources;
ALTER TABLE discovery_resources_0061 RENAME TO discovery_resources;
