-- Retired records (DESIGN 3.7.6): why a record went, and the source IDs a
-- later suggestion is matched by. Retiring a record again after it was
-- added back replaces its row.
CREATE TABLE retirements (
    record_id   TEXT PRIMARY KEY,
    host_id     TEXT NOT NULL,
    retired_on  TEXT NOT NULL,
    reason      TEXT NOT NULL CHECK (length(reason) BETWEEN 1 AND 500),
    installed   TEXT,
    catalog_rev INTEGER NOT NULL
) STRICT;
