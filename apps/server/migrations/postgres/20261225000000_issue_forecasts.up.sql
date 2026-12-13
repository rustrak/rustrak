-- Sentry's `EscalatingGroupForecast` (GH #170): the hourly event limit, one
-- per day for 14 days, of an issue archived until escalating. Made when it
-- is archived and every day after.
CREATE TABLE issue_forecasts (
    issue_id UUID PRIMARY KEY REFERENCES issues(id) ON DELETE CASCADE,
    forecast TEXT NOT NULL,
    date_added TIMESTAMPTZ NOT NULL
);
