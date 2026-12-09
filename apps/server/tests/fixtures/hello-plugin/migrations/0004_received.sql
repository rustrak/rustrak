-- The core events delivered to hello, one row per event id, with how many
-- times each one arrived.
CREATE TABLE received (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    project_id INTEGER,
    data TEXT NOT NULL,
    deliveries INTEGER NOT NULL DEFAULT 1
);
