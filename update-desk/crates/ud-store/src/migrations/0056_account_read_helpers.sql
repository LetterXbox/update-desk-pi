-- PLAN Task 33 Batch 6 (DESIGN 3.7.0, 14.2 step 5, 15.2.4 Finding the
-- account): the read helper staged in each enrolled per-user account's own
-- cache, through that account's login, beside the host's control-login
-- helper in read_helpers. Staging again replaces the row; an account that
-- leaves the enrolment loses its row.
CREATE TABLE IF NOT EXISTS account_read_helpers (
    host_id      TEXT NOT NULL,
    account      TEXT NOT NULL,
    platform     TEXT NOT NULL,
    sha256       TEXT NOT NULL CHECK (length(sha256) = 64),
    path         TEXT NOT NULL CHECK (substr(path, 1, 1) = '/'),
    hash_program TEXT NOT NULL,
    staged_at    TEXT NOT NULL,
    PRIMARY KEY (host_id, account)
) STRICT;
