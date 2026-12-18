-- The errors sent while a session replay was recording, from the event's
-- contexts.replay. A table of its own rather than a column on events: the
-- error can arrive before the replay's first segment, and deleting the
-- event (retention, its issue) takes the link with it.
CREATE TABLE replay_errors (
    event_id UUID PRIMARY KEY REFERENCES events(id) ON DELETE CASCADE,
    project_id INTEGER NOT NULL,
    replay_id UUID NOT NULL,
    issue_id UUID NOT NULL,
    -- Off for an issue found in the replay itself (a rage click): the issue
    -- lists the replay, and the replay does not count it as an error.
    is_error BOOLEAN NOT NULL
);
CREATE INDEX idx_replay_errors_replay ON replay_errors(project_id, replay_id);
CREATE INDEX idx_replay_errors_issue ON replay_errors(issue_id);
