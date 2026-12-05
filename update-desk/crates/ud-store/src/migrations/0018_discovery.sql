-- Assistant-led discovery (DESIGN 7.8; PLAN Task 20b Part 1).
--
-- Per host: whether the assistant may explore it, the roots the owner
-- authorized, and the owner's own denylist patterns (JSON arrays).
CREATE TABLE discovery_hosts (
    host_id  TEXT PRIMARY KEY,
    enabled  INTEGER NOT NULL CHECK (enabled IN (0, 1)),
    roots    TEXT NOT NULL,
    denylist TEXT NOT NULL
) STRICT;

-- A session the owner started for one host, with its budget. It is bound
-- to the first assistant launch that uses it; no other launch may.
CREATE TABLE discovery_sessions (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    host_id    TEXT NOT NULL,
    request    TEXT,
    launch_id  TEXT,
    ops_left   INTEGER NOT NULL CHECK (ops_left >= 0),
    bytes_left INTEGER NOT NULL CHECK (bytes_left >= 0),
    expires_at TEXT NOT NULL,
    created_at TEXT NOT NULL,
    ended_at   TEXT
) STRICT;

-- Every operation, its target, its size and how it went.
CREATE TABLE discovery_log (
    id      INTEGER PRIMARY KEY,
    session INTEGER NOT NULL REFERENCES discovery_sessions (id) ON DELETE CASCADE,
    op      TEXT NOT NULL,
    target  TEXT NOT NULL,
    bytes   INTEGER NOT NULL,
    outcome TEXT NOT NULL,
    at      TEXT NOT NULL
) STRICT;

-- The owner's answer for one path in one session.
CREATE TABLE discovery_consents (
    session INTEGER NOT NULL REFERENCES discovery_sessions (id) ON DELETE CASCADE,
    path    TEXT NOT NULL,
    state   TEXT NOT NULL CHECK (state IN ('requested', 'allowed', 'refused')),
    at      TEXT NOT NULL,
    PRIMARY KEY (session, path)
) STRICT;
