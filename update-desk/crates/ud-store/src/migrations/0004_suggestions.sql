-- Unsaved suggestions from discovery or the assistant (DESIGN 3.1). They
-- never affect the catalog until the owner accepts one.

CREATE TABLE suggestions (
    id               INTEGER PRIMARY KEY AUTOINCREMENT,
    host_id          TEXT NOT NULL,
    record_id        TEXT NOT NULL,
    name             TEXT NOT NULL,
    installed        TEXT NOT NULL,
    upstream         TEXT,
    observed_version TEXT,
    source           TEXT NOT NULL,
    status           TEXT NOT NULL CHECK (status IN ('unsaved', 'accepted', 'dismissed')),
    created_at       TEXT NOT NULL,
    decided_at       TEXT
) STRICT;
CREATE INDEX suggestions_unsaved ON suggestions(status, host_id, record_id);
