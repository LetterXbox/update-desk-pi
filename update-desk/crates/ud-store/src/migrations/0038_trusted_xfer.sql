-- PLAN Task 28 Part B2b.
--
-- The one account helper release the desk trusts (`ud-xfer`, run as an
-- item's account for user-level backups kept on the desk): its version and
-- SHA-256, set from the release helper the desk read at start and kept when
-- a later start has none, as `trusted_wrapper` (0035) is for the root
-- wrapper. Before a user-level item's first helper request, the desk checks
-- that the program installed on the host has this SHA-256. A newly read
-- release with another SHA-256 replaces it; the replaced one is kept beside
-- it for the install pages to name. The row is replaced, never deleted.
CREATE TABLE trusted_xfer (
    id               INTEGER PRIMARY KEY CHECK (id = 1),
    version          TEXT NOT NULL CHECK (length(version) BETWEEN 1 AND 64),
    sha256           TEXT NOT NULL CHECK (length(sha256) = 64),
    trusted_at       TEXT NOT NULL,
    previous_version TEXT CHECK (previous_version IS NULL OR length(previous_version) BETWEEN 1 AND 64),
    previous_sha256  TEXT CHECK (previous_sha256 IS NULL OR length(previous_sha256) = 64),
    CHECK ((previous_version IS NULL) = (previous_sha256 IS NULL))
) STRICT;

CREATE TRIGGER trusted_xfer_kept
BEFORE DELETE ON trusted_xfer
BEGIN
    SELECT RAISE(ABORT, 'the trusted account helper release is replaced, never deleted');
END;
