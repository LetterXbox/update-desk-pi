-- PLAN Task 33 Batch 5 (DESIGN 15.2.4): whether a host's recorded machine
-- id is its current one. A probe that tried to read it and could not, or a
-- new host key without a read, keeps the recorded id for the lock's
-- duplicate rule but leaves it not current, so the host's machine is
-- unknown to account methods until a probe reads it again.
CREATE TABLE IF NOT EXISTS host_machine_current (
    host_id TEXT PRIMARY KEY,
    current INTEGER NOT NULL CHECK (current IN (0, 1))
);
INSERT OR IGNORE INTO host_machine_current(host_id, current)
    SELECT host_id, 1 FROM host_machines WHERE machine_id_sha256 IS NOT NULL;
