-- Documentation resources of a discovery session (DESIGN 7.8; PLAN Task
-- 20b Part 2): canonical `https` URLs the backend listed, from structured
-- extraction (`extracted`), upstream metadata it fetched itself
-- (`upstream`) or the owner (`owner`). The assistant names one by id; it
-- never composes a URL.
CREATE TABLE discovery_resources (
    id       INTEGER PRIMARY KEY AUTOINCREMENT,
    session  INTEGER NOT NULL REFERENCES discovery_sessions (id) ON DELETE CASCADE,
    url      TEXT NOT NULL,
    source   TEXT NOT NULL CHECK (source IN ('extracted', 'upstream', 'owner')),
    added_at TEXT NOT NULL,
    UNIQUE (session, url)
) STRICT;
