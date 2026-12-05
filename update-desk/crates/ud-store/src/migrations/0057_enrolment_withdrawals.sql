-- DESIGN 2.1 item 13: a destination change withdraws the host's enrolment
-- until it is enrolled again. Revisions are immutable, so the withdrawal is
-- its own row, written with the host's cleanup; a revision with one is
-- never the host's current enrolment, even once the destination is changed
-- back, and the next enrolment writes a new revision.
CREATE TABLE IF NOT EXISTS host_enrolment_withdrawals (
    host_id      TEXT NOT NULL,
    rev          INTEGER NOT NULL,
    withdrawn_at TEXT NOT NULL,
    PRIMARY KEY (host_id, rev)
) STRICT;
