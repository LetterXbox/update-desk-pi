-- Every new session sweeps idle ones first (DESIGN 14.13); the sweep finds
-- them by `last_seen`.
CREATE INDEX sessions_last_seen ON sessions(last_seen);
