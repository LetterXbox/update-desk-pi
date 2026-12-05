-- Review P422 finding 1d: the reset of a host's set-up when another or an
-- unconfirmed machine answered, kept for its Monitoring row until the
-- owner dismisses it or a later reset replaces it. Additive: no binding is
-- read or changed.
CREATE TABLE IF NOT EXISTS host_reset_notices (
    host_id TEXT PRIMARY KEY,
    reason  TEXT NOT NULL CHECK (reason IN ('another', 'unconfirmed')),
    at      TEXT NOT NULL
) STRICT;
