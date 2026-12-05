-- Review P423 A.2: each reset notice gets an id never used before, so a
-- Dismiss removes only the notice its page showed: a later reset of the
-- host is a new notice and stays on the row, even at the same time.
-- SQLite cannot add an AUTOINCREMENT key, so the table is rebuilt in
-- place, its notices kept under new ids.
CREATE TABLE host_reset_notices_v2 (
    id      INTEGER PRIMARY KEY AUTOINCREMENT,
    host_id TEXT NOT NULL UNIQUE,
    reason  TEXT NOT NULL CHECK (reason IN ('another', 'unconfirmed')),
    at      TEXT NOT NULL
) STRICT;

INSERT INTO host_reset_notices_v2(host_id, reason, at)
    SELECT host_id, reason, at FROM host_reset_notices ORDER BY host_id;

DROP TABLE host_reset_notices;

ALTER TABLE host_reset_notices_v2 RENAME TO host_reset_notices;
