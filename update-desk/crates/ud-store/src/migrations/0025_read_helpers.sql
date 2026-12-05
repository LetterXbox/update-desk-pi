-- The staged read helper per host (DESIGN 3.7.0): which build was staged,
-- where, and the registry hash program that checks it before each use.
-- Staging again replaces the row.
CREATE TABLE read_helpers (
    host_id      TEXT PRIMARY KEY,
    platform     TEXT NOT NULL,
    sha256       TEXT NOT NULL CHECK (length(sha256) = 64),
    path         TEXT NOT NULL CHECK (substr(path, 1, 1) = '/'),
    hash_program TEXT NOT NULL,
    staged_at    TEXT NOT NULL
) STRICT;
