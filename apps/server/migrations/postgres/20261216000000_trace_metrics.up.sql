-- Application metrics (#613): Sentry's `trace_metric` items, one row per
-- sample as SDKs send them (they batch, never pre-aggregate). Shaped like
-- `logs`: denormalized columns to query on, the typed attribute map verbatim.
CREATE TABLE trace_metrics (
    id          UUID PRIMARY KEY,
    project_id  INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    dedupe_key  TEXT,

    trace_id    VARCHAR(64) NOT NULL,
    span_id     VARCHAR(32),

    name        TEXT NOT NULL,
    metric_type VARCHAR(16) NOT NULL,
    unit        VARCHAR(16),
    value       DOUBLE PRECISION NOT NULL,
    -- How many samples it stands for: 1 / `sentry.client_sample_rate`.
    -- Sums, counts, averages and rates are weighted by it, as Sentry
    -- extrapolates sampled metrics.
    weight      DOUBLE PRECISION NOT NULL DEFAULT 1,
    attributes  JSONB NOT NULL DEFAULT '{}',
    environment VARCHAR(64),

    timestamp   TIMESTAMPTZ NOT NULL,
    ingested_at TIMESTAMPTZ NOT NULL
);

-- The metric list and overview group by name, type and unit: in that order
-- the index covers them, so they read the index alone.
CREATE INDEX idx_trace_metrics_project_metric
    ON trace_metrics(project_id, name, metric_type, unit, timestamp);
-- The trace summary counts a trace's metrics.
CREATE INDEX idx_trace_metrics_project_trace ON trace_metrics(project_id, trace_id);
-- Retention deletes by `ingested_at`.
CREATE INDEX idx_trace_metrics_project_ingested ON trace_metrics(project_id, ingested_at);
CREATE UNIQUE INDEX idx_trace_metrics_dedupe_key
    ON trace_metrics(project_id, dedupe_key)
    WHERE dedupe_key IS NOT NULL;

-- A new `metrics` resource. Every role that could read logs, its sibling
-- under monitoring, can read metrics too, so a member does not lose the
-- page until an admin edits their role. Any logs permission reads them:
-- writing implies reading.
INSERT INTO role_permissions (role_id, resource, action)
SELECT DISTINCT role_id, 'metrics', 'read' FROM role_permissions
WHERE resource = 'logs'
ON CONFLICT DO NOTHING;
