-- Approved batches (DESIGN 4.4). The snapshot columns are immutable: a
-- trigger refuses any update of them and any deletion of a batch.
-- Batch and item states (DESIGN 5): non-terminal `approved`, `running`;
-- terminal `completed`, `partial`, `failed`, `stopped`, `expired`.

CREATE TABLE batches (
    batch_id        TEXT PRIMARY KEY,
    plan_id         TEXT NOT NULL UNIQUE REFERENCES plans(plan_id),
    snapshot_json   TEXT NOT NULL,
    snapshot_sha256 TEXT NOT NULL,
    approved_at     TEXT NOT NULL,
    expires_at      TEXT NOT NULL,
    state           TEXT NOT NULL CHECK (state IN
        ('approved', 'running', 'completed', 'partial', 'failed', 'stopped', 'expired'))
) STRICT;

CREATE TABLE batch_items (
    batch_id  TEXT NOT NULL REFERENCES batches(batch_id),
    item_id   TEXT NOT NULL,
    host_id   TEXT NOT NULL,
    record_id TEXT NOT NULL,
    state     TEXT NOT NULL,
    PRIMARY KEY (batch_id, item_id)
) STRICT;
CREATE INDEX batch_items_record ON batch_items(host_id, record_id);

CREATE TRIGGER batches_snapshot_immutable
BEFORE UPDATE OF batch_id, plan_id, snapshot_json, snapshot_sha256, approved_at, expires_at ON batches
BEGIN
    SELECT RAISE(ABORT, 'batch snapshots are immutable');
END;

CREATE TRIGGER batches_no_delete
BEFORE DELETE ON batches
BEGIN
    SELECT RAISE(ABORT, 'batches are never deleted');
END;

CREATE TRIGGER batch_items_identity_immutable
BEFORE UPDATE OF batch_id, item_id, host_id, record_id ON batch_items
BEGIN
    SELECT RAISE(ABORT, 'batch items are immutable');
END;

-- Gate 3: recorded "Accept major target" decisions.
CREATE TABLE major_acceptances (
    record_id      TEXT NOT NULL,
    target_version TEXT NOT NULL,
    accepted_at    TEXT NOT NULL,
    PRIMARY KEY (record_id, target_version)
) STRICT;
