-- DESIGN 15.2.4: an account's read helper is bound to the account's
-- enrolment and the machine it was staged on: the login key the host's
-- current enrolment names for the account, and the host's current machine
-- id, then. It is used only while the current enrolment still enrols the
-- account with that key and the id is still current. Helpers staged before
-- this have neither, so each account stages again.
CREATE TABLE account_read_helpers_0058 (
    host_id        TEXT NOT NULL,
    account        TEXT NOT NULL,
    platform       TEXT NOT NULL,
    sha256         TEXT NOT NULL CHECK (length(sha256) = 64),
    path           TEXT NOT NULL CHECK (substr(path, 1, 1) = '/'),
    hash_program   TEXT NOT NULL,
    staged_at      TEXT NOT NULL,
    machine_sha256 TEXT,
    login_key_id   TEXT,
    PRIMARY KEY (host_id, account)
) STRICT;
INSERT INTO account_read_helpers_0058(host_id, account, platform, sha256, path, hash_program,
                                      staged_at)
    SELECT host_id, account, platform, sha256, path, hash_program, staged_at
    FROM account_read_helpers;
DROP TABLE account_read_helpers;
ALTER TABLE account_read_helpers_0058 RENAME TO account_read_helpers;
