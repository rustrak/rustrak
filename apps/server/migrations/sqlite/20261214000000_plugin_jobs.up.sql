-- Background jobs plugins queued with ctx.enqueue, until they run. A job
-- that succeeds, or fails its last attempt, is deleted.
CREATE TABLE plugin_jobs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    plugin_id TEXT NOT NULL REFERENCES plugins(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    -- JSON, as the plugin serialized it.
    payload TEXT NOT NULL,
    -- The project of the call that queued it; NULL from the instance.
    project_id INTEGER REFERENCES projects(id) ON DELETE CASCADE,
    -- Unix seconds: when it may run next.
    run_at BIGINT NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX plugin_jobs_due ON plugin_jobs (run_at, id);
CREATE INDEX plugin_jobs_by_plugin ON plugin_jobs (plugin_id);
