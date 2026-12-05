-- Rendered plans (DESIGN 4.1). A new render supersedes every earlier plan;
-- only the current one can be approved (PLAN Task 10).

CREATE TABLE plans (
    plan_id       TEXT PRIMARY KEY,
    catalog_rev   INTEGER NOT NULL,
    created_at    TEXT NOT NULL,
    plan_json     TEXT NOT NULL,
    superseded_at TEXT
) STRICT;
CREATE INDEX plans_current ON plans(superseded_at);
