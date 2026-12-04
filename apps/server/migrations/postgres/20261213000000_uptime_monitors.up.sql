-- Uptime monitors (Sentry Uptime Monitoring).
-- The server requests a URL on an interval; every request is one check.
CREATE TABLE uptime_monitors (
    id              UUID PRIMARY KEY,
    project_id      INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    name            VARCHAR(128) NOT NULL,
    environment     VARCHAR(64) NOT NULL,
    -- Validated UptimeConfig: url, method, headers, body, interval, timeout, thresholds.
    config          JSONB NOT NULL,
    -- active | disabled
    status          VARCHAR(16) NOT NULL DEFAULT 'active',
    -- ok | failed (incident open)
    uptime_status   VARCHAR(16) NOT NULL DEFAULT 'ok',
    -- Checks in a row with the latest result, for the thresholds: kept on
    -- the monitor so storage retention never shortens a streak.
    consecutive_failures  INTEGER NOT NULL DEFAULT 0,
    consecutive_successes INTEGER NOT NULL DEFAULT 0,
    next_check_at   TIMESTAMPTZ,
    last_checked_at TIMESTAMPTZ,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX idx_uptime_monitors_project ON uptime_monitors(project_id);
-- The runner's scan for due checks.
CREATE INDEX idx_uptime_monitors_due ON uptime_monitors(next_check_at);

CREATE TABLE uptime_checks (
    id                 UUID PRIMARY KEY,
    project_id         INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    monitor_id         UUID NOT NULL REFERENCES uptime_monitors(id) ON DELETE CASCADE,
    -- success | failure | missed_window
    status             VARCHAR(16) NOT NULL,
    -- timeout | dns_error | tls_error | connection_error | redirect_error | failure
    status_reason_type VARCHAR(32),
    status_reason      TEXT,
    http_status_code   INTEGER,
    duration_ms        BIGINT,
    trace_id           VARCHAR(32) NOT NULL,
    scheduled_at       TIMESTAMPTZ NOT NULL,
    created_at         TIMESTAMPTZ NOT NULL
);

CREATE INDEX idx_uptime_checks_monitor_date ON uptime_checks(monitor_id, created_at DESC);
-- Retention purge and the storage page.
CREATE INDEX idx_uptime_checks_date ON uptime_checks(created_at);

-- An outage's issue has Sentry's `uptime_domain_failure` type, 21 characters.
ALTER TABLE issues ALTER COLUMN issue_type TYPE VARCHAR(32);
