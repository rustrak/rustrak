CREATE TABLE gitlab_outbox (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    issue_id TEXT NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
    source_binding TEXT NOT NULL REFERENCES gitlab_repositories(binding) ON DELETE CASCADE,
    origin_link INTEGER REFERENCES gitlab_links(id) ON DELETE CASCADE,
    gitlab_link INTEGER REFERENCES gitlab_links(id) ON DELETE CASCADE,
    github_app INTEGER REFERENCES github_app(id) ON DELETE CASCADE,
    github_project INTEGER REFERENCES project_repositories(project_id) ON DELETE CASCADE,
    github_link INTEGER REFERENCES issue_external_links(id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('backlink', 'comment', 'status', 'assignee')),
    value TEXT,
    project INTEGER,
    delivery TEXT,
    attempts INTEGER NOT NULL DEFAULT 0,
    next_attempt INTEGER NOT NULL DEFAULT 0,
    CHECK ((gitlab_link IS NULL) <> (github_link IS NULL)),
    UNIQUE (kind, github_link)
);
INSERT INTO gitlab_outbox (issue_id, gitlab_link, github_link, source_binding, origin_link,
    github_app, github_project, project, delivery, kind, value, attempts, next_attempt)
SELECT issue_id, gitlab_link, github_link, source_binding, origin_link,
    github_app, github_project, project, delivery, kind, value, attempts, next_attempt
FROM repository_outbox WHERE gitea_link IS NULL ORDER BY id;
DROP TABLE repository_outbox;
CREATE UNIQUE INDEX gitlab_outbox_target ON gitlab_outbox(kind, gitlab_link) WHERE kind <> 'comment';
CREATE INDEX gitlab_outbox_due ON gitlab_outbox(next_attempt, id);
CREATE INDEX gitlab_outbox_delivery ON gitlab_outbox(project, delivery);
CREATE INDEX gitlab_outbox_issue ON gitlab_outbox(issue_id, kind);
DROP INDEX users_gitea_login;
ALTER TABLE users DROP COLUMN gitea_login;
DROP TABLE gitea_comments;
DROP TABLE gitea_commits;
DROP VIEW gitea_active_links;
DROP TABLE gitea_links;
DROP TABLE gitea_repositories;
DROP TABLE gitea_connection;
