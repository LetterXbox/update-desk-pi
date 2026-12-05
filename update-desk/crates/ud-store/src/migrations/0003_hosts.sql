-- Host enrollment and observed identity (DESIGN 3.1). The app-owned
-- known_hosts file is what ssh checks; these rows record what the owner
-- confirmed and what the fixed probes observed, for display and snapshots.

CREATE TABLE host_keys (
    host_id     TEXT PRIMARY KEY,
    fingerprint TEXT NOT NULL,
    key_type    TEXT NOT NULL,
    enrolled_at TEXT NOT NULL
) STRICT;

CREATE TABLE host_identity (
    host_id     TEXT PRIMARY KEY,
    user_name   TEXT NOT NULL,
    uid         INTEGER NOT NULL,
    quoting_ok  INTEGER NOT NULL,
    observed_at TEXT NOT NULL
) STRICT;
