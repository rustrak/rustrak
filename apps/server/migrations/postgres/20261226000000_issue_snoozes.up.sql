-- Sentry's `GroupSnooze` (GH #170): what lifts an issue archived until a
-- condition is met. Ended at `until_at`, or once it has had `event_count`
-- more events (in `event_window` minutes, when set), or `user_count` more
-- users (in `user_window` minutes). `times_seen` and `users_seen` are the
-- issue's counts when it was archived, which the counts without a window
-- are measured from.
CREATE TABLE issue_snoozes (
    issue_id UUID PRIMARY KEY REFERENCES issues(id) ON DELETE CASCADE,
    until_at TIMESTAMPTZ,
    event_count BIGINT,
    event_window BIGINT,
    user_count BIGINT,
    user_window BIGINT,
    times_seen BIGINT NOT NULL,
    users_seen BIGINT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL
);
CREATE INDEX idx_issue_snoozes_until ON issue_snoozes(until_at) WHERE until_at IS NOT NULL;
