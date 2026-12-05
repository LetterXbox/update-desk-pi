-- A consent allows one read (review P63-C6): an allowed read is marked
-- `used` when it is taken, atomically, and a later read of the same path
-- needs the owner again. The table is rebuilt for the new state.
CREATE TABLE discovery_consents_new (
    session INTEGER NOT NULL REFERENCES discovery_sessions (id) ON DELETE CASCADE,
    path    TEXT NOT NULL,
    state   TEXT NOT NULL CHECK (state IN ('requested', 'allowed', 'refused', 'used')),
    at      TEXT NOT NULL,
    PRIMARY KEY (session, path)
) STRICT;

INSERT INTO discovery_consents_new (session, path, state, at)
    SELECT session, path, state, at FROM discovery_consents;

DROP TABLE discovery_consents;

ALTER TABLE discovery_consents_new RENAME TO discovery_consents;
