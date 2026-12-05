-- Owner authentication (DESIGN 9.1). Secrets are stored only as hashes:
-- the setup code and session IDs as SHA-256, the password as Argon2id.

CREATE TABLE owner (
    id            INTEGER PRIMARY KEY CHECK (id = 1),
    password_hash TEXT NOT NULL,
    created_at    TEXT NOT NULL,
    updated_at    TEXT NOT NULL
) STRICT;

-- At most one pending setup code; consumed atomically.
CREATE TABLE setup_codes (
    code_hash  TEXT PRIMARY KEY,
    expires_at TEXT NOT NULL
) STRICT;

CREATE TABLE sessions (
    id_hash    TEXT PRIMARY KEY,
    csrf_token TEXT NOT NULL,
    created_at TEXT NOT NULL,
    last_seen  TEXT NOT NULL,
    auth_at    TEXT NOT NULL
) STRICT;
