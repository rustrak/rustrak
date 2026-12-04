-- Metric monitors (#613): a threshold on a metric query, evaluated over its
-- window as often as Sentry's resolution for it says. Crossing it opens an
-- issue through the digest, as Sentry's metric monitors do; `status` is
-- where it stood at the last run, so only a change is reported.
CREATE TABLE metric_monitors (
    id              UUID PRIMARY KEY,
    project_id      INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    name            TEXT NOT NULL,

    metric_name     TEXT NOT NULL,
    metric_type     VARCHAR(16) NOT NULL,
    -- Sentry tells a metric by its unit too: `none` for samples sent
    -- without one, NULL for any.
    metric_unit     VARCHAR(32),
    aggregate       VARCHAR(16) NOT NULL,
    query           TEXT,
    environment     VARCHAR(64),

    window_minutes  BIGINT NOT NULL,
    comparison      VARCHAR(8) NOT NULL,
    threshold       DOUBLE PRECISION NOT NULL,

    status          VARCHAR(16) NOT NULL DEFAULT 'ok',
    last_value      DOUBLE PRECISION,
    last_evaluated_at TIMESTAMPTZ,

    created_at      TIMESTAMPTZ NOT NULL,
    updated_at      TIMESTAMPTZ NOT NULL
);

CREATE INDEX idx_metric_monitors_project ON metric_monitors(project_id, name);
