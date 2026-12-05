-- DESIGN 2.1 item 13: a destination change made before 0057 recorded no
-- withdrawal, so a host moved away and back then still looks enrolled. The
-- store's migration step for this file (`enrolments::withdraw_unproven_in`)
-- withdraws, in the same transaction, every enrolment revision of a host
-- whose catalog history does not prove its transport unchanged since it
-- first appeared, unless the revision after the host's latest withdrawal
-- was first observed after that withdrawn revision's last observation.
-- Revisions are kept for evidence; none is deleted.
CREATE TABLE IF NOT EXISTS host_enrolment_withdrawals (
    host_id      TEXT NOT NULL,
    rev          INTEGER NOT NULL,
    withdrawn_at TEXT NOT NULL,
    PRIMARY KEY (host_id, rev)
) STRICT;
