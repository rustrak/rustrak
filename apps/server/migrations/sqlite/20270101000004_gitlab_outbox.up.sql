-- One pending write per destination. A new local field value supersedes
-- the old delivery. Unlinking either end or replacing the primary binding
-- cancels the work. No credentials or webhook payloads are retained.
CREATE TABLE gitlab_outbox (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    issue_id TEXT NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
    source_binding TEXT NOT NULL REFERENCES gitlab_repositories(binding) ON DELETE CASCADE,
    origin_link INTEGER REFERENCES gitlab_links(id) ON DELETE CASCADE,
    gitlab_link INTEGER REFERENCES gitlab_links(id) ON DELETE CASCADE,
    github_app INTEGER REFERENCES github_app(id) ON DELETE CASCADE,
    github_project INTEGER REFERENCES project_repositories(project_id) ON DELETE CASCADE,
    github_link INTEGER REFERENCES issue_external_links(id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('backlink', 'status', 'assignee')),
    value TEXT,
    project INTEGER,
    delivery TEXT,
    attempts INTEGER NOT NULL DEFAULT 0,
    next_attempt INTEGER NOT NULL DEFAULT 0,
    CHECK ((gitlab_link IS NULL) <> (github_link IS NULL)),
    UNIQUE (kind, gitlab_link),
    UNIQUE (kind, github_link)
);
CREATE INDEX gitlab_outbox_due ON gitlab_outbox(next_attempt, id);
CREATE INDEX gitlab_outbox_delivery ON gitlab_outbox(project, delivery);
CREATE INDEX gitlab_outbox_issue ON gitlab_outbox(issue_id, kind);
