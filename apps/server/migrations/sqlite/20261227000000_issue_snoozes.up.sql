-- Sentry's `GroupSnooze` (GH #170): what lifts an issue archived until a
-- condition is met. Ended at `until_at`, or once it has had `event_count`
-- more events (in `event_window` minutes, when set), or `user_count` more
-- users (in `user_window` minutes). `times_seen` and `users_seen` are the
-- issue's counts when it was archived, which the counts without a window
-- are measured from.
CREATE TABLE issue_snoozes (
    issue_id TEXT PRIMARY KEY REFERENCES issues(id) ON DELETE CASCADE,
    until_at TEXT,
    event_count INTEGER,
    event_window INTEGER,
    user_count INTEGER,
    user_window INTEGER,
    times_seen INTEGER NOT NULL,
    users_seen INTEGER NOT NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX idx_issue_snoozes_until ON issue_snoozes(until_at) WHERE until_at IS NOT NULL;
