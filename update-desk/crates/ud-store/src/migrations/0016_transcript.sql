-- The assistant panel's transcript (DESIGN 7.6, 9.4; PLAN Task 19). Pi runs
-- with `--no-session`: this is the only record of a conversation. Every
-- text is stored redacted.
--
-- One conversation per assistant session: the launch it ran in, the
-- configuration revision it used, and how it ended.
CREATE TABLE conversations (
    id         INTEGER PRIMARY KEY,
    launch_id  TEXT NOT NULL,
    config_rev INTEGER NOT NULL,
    started_at TEXT NOT NULL,
    ended_at   TEXT,
    end_reason TEXT
) STRICT;

CREATE TABLE transcript (
    id           INTEGER PRIMARY KEY,
    conversation INTEGER NOT NULL REFERENCES conversations (id) ON DELETE CASCADE,
    role         TEXT NOT NULL CHECK (role IN ('user', 'assistant', 'tool', 'notice')),
    text         TEXT NOT NULL,
    created_at   TEXT NOT NULL
) STRICT;

CREATE INDEX transcript_by_conversation ON transcript (conversation, id);
