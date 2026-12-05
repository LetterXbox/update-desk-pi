-- Review P421 finding 4: each request the assistant makes to read a path
-- has its own id, so an owner's answer names the request it answers and
-- one for a request no longer pending writes nothing. A request pending
-- now is given its id here. Review P421 finding 7: an enrolment revision
-- the replacement cleanup or a repair recorded observed nothing of the
-- host; its clock offset and observation time are not the host's.
-- Additive: no binding is read or changed.
CREATE TABLE IF NOT EXISTS discovery_consent_requests (
    id      INTEGER PRIMARY KEY AUTOINCREMENT,
    session INTEGER NOT NULL REFERENCES discovery_sessions (id) ON DELETE CASCADE,
    path    TEXT NOT NULL,
    at      TEXT NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS discovery_consent_requests_by_path
    ON discovery_consent_requests (session, path, id);
INSERT INTO discovery_consent_requests (session, path, at)
    SELECT c.session, c.path, c.at FROM discovery_consents c
    WHERE c.state = 'requested'
      AND NOT EXISTS (SELECT 1 FROM discovery_consent_requests r
                      WHERE r.session = c.session AND r.path = c.path);
CREATE TABLE IF NOT EXISTS host_enrolment_unobserved (
    host_id TEXT NOT NULL,
    rev     INTEGER NOT NULL,
    PRIMARY KEY (host_id, rev)
) STRICT;
