-- Review P411-4: the full check each published health result was read in,
-- so evidence ties a health result to its check. A row's Re-check and a
-- Restore are no check of the inventory: their results have no row here.
-- Additive: no binding, enrolment or earlier row is read or changed.
CREATE TABLE IF NOT EXISTS health_result_checks (
    seq      INTEGER NOT NULL PRIMARY KEY REFERENCES health_results(seq),
    check_id INTEGER NOT NULL REFERENCES checks(check_id)
) STRICT;

CREATE INDEX IF NOT EXISTS health_result_checks_by_check
    ON health_result_checks(check_id);

CREATE TRIGGER IF NOT EXISTS health_result_checks_immutable
BEFORE UPDATE ON health_result_checks
BEGIN
    SELECT RAISE(ABORT, 'health results are immutable');
END;
