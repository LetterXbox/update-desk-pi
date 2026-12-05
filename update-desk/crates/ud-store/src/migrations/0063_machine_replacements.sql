-- DESIGN 2.1 item 13 (review P416): a host whose machine was replaced at
-- the same destination loses its bindings, as a move does. Each host's
-- binding epoch counts those cleanups; a page's destination token names
-- it, so a page shown before one writes nothing after it. The step run
-- after this migration retires the bindings of every host whose
-- enrolment history at its current destination holds another machine's
-- host key, or a revision this build cannot read.
CREATE TABLE IF NOT EXISTS host_binding_epochs (
    host_id TEXT NOT NULL PRIMARY KEY,
    epoch   INTEGER NOT NULL CHECK (epoch >= 1)
) STRICT, WITHOUT ROWID;
