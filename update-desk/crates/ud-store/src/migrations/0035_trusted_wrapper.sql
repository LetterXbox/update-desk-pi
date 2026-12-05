-- Review P194-C1 (PLAN Task 27 Part E).
--
-- The one root wrapper release the desk trusts: its version and SHA-256,
-- set from the release wrapper the desk read at start and kept when a
-- later start has none. A host's observed wrapper is actionable only when
-- its SHA-256 is this one. A newly read release with another SHA-256
-- replaces it; the replaced one is kept beside it for the install pages
-- to name. The row is replaced, never deleted.
CREATE TABLE trusted_wrapper (
    id               INTEGER PRIMARY KEY CHECK (id = 1),
    version          TEXT NOT NULL CHECK (length(version) BETWEEN 1 AND 64),
    sha256           TEXT NOT NULL CHECK (length(sha256) = 64),
    trusted_at       TEXT NOT NULL,
    previous_version TEXT CHECK (previous_version IS NULL OR length(previous_version) BETWEEN 1 AND 64),
    previous_sha256  TEXT CHECK (previous_sha256 IS NULL OR length(previous_sha256) = 64),
    CHECK ((previous_version IS NULL) = (previous_sha256 IS NULL))
) STRICT;

CREATE TRIGGER trusted_wrapper_kept
BEFORE DELETE ON trusted_wrapper
BEGIN
    SELECT RAISE(ABORT, 'the trusted wrapper release is replaced, never deleted');
END;
