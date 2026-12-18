-- Session replays: one row per replay, updated by each segment as it
-- arrives. The recording itself is a file under REPLAY_STORAGE_PATH.
CREATE TABLE replays (
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    id TEXT NOT NULL,
    started_at TEXT NOT NULL,
    finished_at TEXT NOT NULL,
    segment_count INTEGER NOT NULL,
    -- When the last segment was received: 15 minutes later the replay is
    -- over and its file is compacted.
    last_segment_at TEXT NOT NULL,
    compacted BOOLEAN NOT NULL DEFAULT FALSE,
    -- What its file weighs on disk, kept as segments arrive and when it is
    -- compacted: the storage page sums it instead of walking the files.
    size_bytes INTEGER NOT NULL DEFAULT 0,
    -- What the list shows and filters on, from the first segment that says
    -- it: the first URL, who (email, else username, id or IP), where.
    url TEXT,
    user_label TEXT,
    browser TEXT,
    os TEXT,
    release TEXT,
    environment TEXT,
    -- The pages or screens its segments went through, as Sentry counts them.
    count_urls INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (project_id, id)
);
CREATE INDEX idx_replays_to_compact ON replays(last_segment_at) WHERE NOT compacted;

-- The segments its row counts: an SDK retry of one adds nothing again, and
-- of one that only got as far as the file, what it is missing.
CREATE TABLE replay_segments (
    project_id INTEGER NOT NULL,
    replay_id TEXT NOT NULL,
    segment_id INTEGER NOT NULL,
    PRIMARY KEY (project_id, replay_id, segment_id),
    FOREIGN KEY (project_id, replay_id) REFERENCES replays(project_id, id) ON DELETE CASCADE
) WITHOUT ROWID;

-- The replays someone deleted: what their browser sends afterwards is not
-- stored.
CREATE TABLE deleted_replays (
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    replay_id TEXT NOT NULL,
    PRIMARY KEY (project_id, replay_id)
) WITHOUT ROWID;

-- The clicks in a replay that nothing answered, as Sentry counts them: dead
-- after 7 s without a change on a link or button, rage when clicked 5 times
-- or more. Only those are kept, for the replay's counts and the elements
-- ranked by them; every other click stays in the recording.
CREATE TABLE replay_clicks (
    project_id INTEGER NOT NULL,
    replay_id TEXT NOT NULL,
    -- The element as the SDK names it: `button#pay.primary`.
    selector TEXT NOT NULL,
    is_rage BOOLEAN NOT NULL,
    FOREIGN KEY (project_id, replay_id) REFERENCES replays(project_id, id) ON DELETE CASCADE
);
CREATE INDEX idx_replay_clicks_replay ON replay_clicks(project_id, replay_id);
CREATE INDEX idx_replay_clicks_selector ON replay_clicks(project_id, selector);

-- Sentry's Tags tab: every value each key took across a replay's segments,
-- its own tags and what it says about where it ran (`browser.name`,
-- `releases`, `user.email`...). One row per value. The key is the whole row,
-- so the table is its own index: kept apart, every segment wrote it twice.
CREATE TABLE replay_tags (
    project_id INTEGER NOT NULL,
    replay_id TEXT NOT NULL,
    key TEXT NOT NULL,
    value TEXT NOT NULL,
    PRIMARY KEY (project_id, replay_id, key, value),
    FOREIGN KEY (project_id, replay_id) REFERENCES replays(project_id, id) ON DELETE CASCADE
) WITHOUT ROWID;

-- The traces a replay's segments name (`trace_ids`): Sentry's Trace tab
-- lists their transactions.
CREATE TABLE replay_traces (
    project_id INTEGER NOT NULL,
    replay_id TEXT NOT NULL,
    trace_id TEXT NOT NULL,
    PRIMARY KEY (project_id, replay_id, trace_id),
    FOREIGN KEY (project_id, replay_id) REFERENCES replays(project_id, id) ON DELETE CASCADE
) WITHOUT ROWID;

-- Every page or screen a replay went through, once each: what the list's
-- search looks in, where `replays.url` is only the first.
CREATE TABLE replay_urls (
    project_id INTEGER NOT NULL,
    replay_id TEXT NOT NULL,
    url TEXT NOT NULL,
    PRIMARY KEY (project_id, replay_id, url),
    FOREIGN KEY (project_id, replay_id) REFERENCES replays(project_id, id) ON DELETE CASCADE
) WITHOUT ROWID;

-- Sentry's `sentry:replay_rage_click_issues` and
-- `sentry:replay_hydration_error_issues`: whether each raises an issue.
ALTER TABLE projects ADD COLUMN replay_rage_click_issues BOOLEAN NOT NULL DEFAULT TRUE;
ALTER TABLE projects ADD COLUMN replay_hydration_error_issues BOOLEAN NOT NULL DEFAULT TRUE;
