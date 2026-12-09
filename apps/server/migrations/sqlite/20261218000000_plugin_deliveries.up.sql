-- Rustrak's events on their way to the plugins that subscribe to them: one
-- row per plugin and event, written with the change that caused it. A row
-- delivered (or dropped after its last attempt) stays a week with done_at
-- set, so a replay of the same event finds it and queues nothing twice.
CREATE TABLE plugin_deliveries (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    plugin_id TEXT NOT NULL REFERENCES plugins(id) ON DELETE CASCADE,
    -- The event's id, the same for every plugin: "issue.created:<event id>".
    event_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    version INTEGER NOT NULL,
    project_id INTEGER REFERENCES projects(id) ON DELETE CASCADE,
    -- Unix seconds.
    occurred_at BIGINT NOT NULL,
    -- JSON: the event's data.
    data TEXT NOT NULL,
    -- Unix seconds: when it may be delivered next.
    run_at BIGINT NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0,
    -- Unix seconds: when it was delivered or dropped; NULL while pending.
    done_at BIGINT,
    UNIQUE (plugin_id, event_id)
);

CREATE INDEX plugin_deliveries_pending ON plugin_deliveries (plugin_id, run_at, id)
    WHERE done_at IS NULL;
CREATE INDEX plugin_deliveries_done ON plugin_deliveries (done_at)
    WHERE done_at IS NOT NULL;
