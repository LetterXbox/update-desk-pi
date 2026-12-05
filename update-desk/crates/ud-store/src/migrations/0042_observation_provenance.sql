-- Owner decision 53, review P250-C1 (PLAN Task 28c Part A).
--
-- Who wrote the card whose checker run recorded an observation, and the
-- checker version of that run: what decides whether its installed value
-- may be shown on a page or to Pi (DESIGN 14.2 *Answer to review P246*,
-- C2). It is kept with the observation, so the rule never depends on the
-- run's row, which a scheduled re-check's retention removes.
--
-- An observation a checker run recorded before this revision gets the
-- run's values when that run is still kept. One whose run is gone has no
-- row here, and an observation of origin `card_check` without a row is
-- never shown (the conservative side). Observations of the version-1
-- engine are not checker runs' and need none.
CREATE TABLE IF NOT EXISTS observation_provenance (
    seq             INTEGER NOT NULL PRIMARY KEY REFERENCES observations(seq),
    authored_by     TEXT NOT NULL CHECK (authored_by IN ('owner', 'assistant')),
    checker_version TEXT NOT NULL
) STRICT;

INSERT OR IGNORE INTO observation_provenance(seq, authored_by, checker_version)
    SELECT installed_obs, authored_by, checker_version FROM card_checks
    WHERE installed_obs IS NOT NULL;
INSERT OR IGNORE INTO observation_provenance(seq, authored_by, checker_version)
    SELECT upstream_obs, authored_by, checker_version FROM card_checks
    WHERE upstream_obs IS NOT NULL;

-- Like the observations it describes, it is never changed or removed.
CREATE TRIGGER IF NOT EXISTS observation_provenance_no_update
BEFORE UPDATE ON observation_provenance
BEGIN
    SELECT RAISE(ABORT, 'observation provenance is append-only');
END;
CREATE TRIGGER IF NOT EXISTS observation_provenance_no_delete
BEFORE DELETE ON observation_provenance
BEGIN
    SELECT RAISE(ABORT, 'observation provenance is append-only');
END;
