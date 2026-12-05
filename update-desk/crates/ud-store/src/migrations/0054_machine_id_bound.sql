-- PLAN Task 33 Batch 6 (DESIGN 15.2.4; review P348 finding 1): a host's
-- machine id is current only for the host key it was read through, which
-- must still be the host's trusted key. No stored id is current until a
-- probe reads it again, whether the store ran 0053 before or runs it now:
-- a historical id cannot establish that the host is another machine.
CREATE TABLE host_machine_current_0054 (
    host_id TEXT PRIMARY KEY,
    current INTEGER NOT NULL CHECK (current IN (0, 1)),
    host_key TEXT
);
INSERT INTO host_machine_current_0054(host_id, current)
    SELECT host_id, 0 FROM host_machine_current;
DROP TABLE host_machine_current;
ALTER TABLE host_machine_current_0054 RENAME TO host_machine_current;
