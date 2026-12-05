-- Record cards and proposed commands on suggestions (DESIGN 3.1, 3.6), and
-- the owner's per-command trust before acceptance. `installed` is '' when a
-- suggestion has no built-in installed probe.

ALTER TABLE suggestions ADD COLUMN about TEXT;
ALTER TABLE suggestions ADD COLUMN evidence TEXT NOT NULL DEFAULT '[]';
ALTER TABLE suggestions ADD COLUMN proposed TEXT NOT NULL DEFAULT '[]';

CREATE TABLE proposed_trust (
    suggestion_id INTEGER NOT NULL REFERENCES suggestions(id),
    command_id    TEXT NOT NULL,
    digest        TEXT NOT NULL,
    trusted_at    TEXT NOT NULL,
    PRIMARY KEY (suggestion_id, command_id)
) STRICT;
