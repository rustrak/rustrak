-- One instance, one account. Rustrak makes the webhook secret, so one webhook
-- on an organization can serve every repository in it.
CREATE TABLE gitea_connection (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    web_url TEXT NOT NULL,
    access_token TEXT NOT NULL,
    webhook_secret TEXT NOT NULL,
    username TEXT NOT NULL,
    issue_template TEXT NOT NULL DEFAULT '{}',
    last_webhook_at TEXT
);

CREATE TABLE gitea_repositories (
    project_id INTEGER PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    connection_id INTEGER NOT NULL DEFAULT 1 REFERENCES gitea_connection(id) ON DELETE CASCADE,
    -- Stable across renames and transfers, unlike the name.
    repo_id INTEGER NOT NULL,
    repo_full_name TEXT NOT NULL,
    -- As the instance gives it: people may open it at another address than
    -- the one Rustrak connects to.
    html_url TEXT NOT NULL,
    default_branch TEXT NOT NULL,
    code_mappings TEXT NOT NULL,
    auto_create_issues BOOLEAN NOT NULL,
    auto_create_conditions TEXT NOT NULL,
    issue_template TEXT NOT NULL DEFAULT '{}',
    codeowners TEXT,
    codeowners_synced_at TEXT
);
CREATE INDEX gitea_repository_remote ON gitea_repositories(repo_id);

-- A link outlives the connection. Another instance reuses the same small
-- repository ids, so the address is part of what a link points at.
CREATE TABLE gitea_links (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    issue_id TEXT NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
    web_url TEXT NOT NULL,
    repo_id INTEGER NOT NULL,
    repo_full_name TEXT NOT NULL,
    number INTEGER NOT NULL,
    title TEXT NOT NULL,
    url TEXT NOT NULL,
    state TEXT NOT NULL,
    created_at TEXT NOT NULL,
    UNIQUE (web_url, repo_id, number, issue_id)
);
CREATE INDEX gitea_link_issue ON gitea_links(issue_id);

-- The links that sync: to the repository their project points at now.
CREATE VIEW gitea_active_links AS
    SELECT l.*, r.project_id
    FROM gitea_links l
    JOIN issues i ON i.id = l.issue_id
    JOIN gitea_repositories r ON r.project_id = i.project_id AND r.repo_id = l.repo_id
    JOIN gitea_connection c ON c.web_url = l.web_url;

CREATE TABLE gitea_commits (
    project_id INTEGER NOT NULL REFERENCES gitea_repositories(project_id) ON DELETE CASCADE,
    repo_full_name TEXT NOT NULL,
    sha TEXT NOT NULL,
    message TEXT NOT NULL,
    author_name TEXT NOT NULL,
    author_login TEXT,
    url TEXT NOT NULL,
    files TEXT NOT NULL,
    committed_at TEXT NOT NULL,
    PRIMARY KEY (project_id, sha)
);
CREATE INDEX gitea_commit_time ON gitea_commits(project_id, committed_at DESC);

-- The comments already copied, so a redelivery does not copy one again.
CREATE TABLE gitea_comments (
    link_id INTEGER NOT NULL REFERENCES gitea_links(id) ON DELETE CASCADE,
    comment_id INTEGER NOT NULL,
    PRIMARY KEY (link_id, comment_id)
);

ALTER TABLE users ADD COLUMN gitea_login TEXT;
CREATE UNIQUE INDEX users_gitea_login ON users(LOWER(gitea_login));

-- gitlab_outbox, for every provider. The columns from source_binding to
-- delivery say what a GitLab write depends on; the others leave them empty.
CREATE TABLE repository_outbox (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    issue_id TEXT NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
    gitlab_link INTEGER REFERENCES gitlab_links(id) ON DELETE CASCADE,
    gitea_link INTEGER REFERENCES gitea_links(id) ON DELETE CASCADE,
    github_link INTEGER REFERENCES issue_external_links(id) ON DELETE CASCADE,
    source_binding TEXT REFERENCES gitlab_repositories(binding) ON DELETE CASCADE,
    origin_link INTEGER REFERENCES gitlab_links(id) ON DELETE CASCADE,
    github_app INTEGER REFERENCES github_app(id) ON DELETE CASCADE,
    github_project INTEGER REFERENCES project_repositories(project_id) ON DELETE CASCADE,
    project INTEGER,
    delivery TEXT,
    kind TEXT NOT NULL CHECK (kind IN ('backlink', 'comment', 'status', 'assignee')),
    value TEXT,
    attempts INTEGER NOT NULL DEFAULT 0,
    next_attempt INTEGER NOT NULL DEFAULT 0,
    CHECK ((CASE WHEN gitlab_link IS NULL THEN 0 ELSE 1 END)
         + (CASE WHEN gitea_link IS NULL THEN 0 ELSE 1 END)
         + (CASE WHEN github_link IS NULL THEN 0 ELSE 1 END) = 1),
    CHECK (gitlab_link IS NULL OR source_binding IS NOT NULL),
    UNIQUE (kind, github_link)
);
INSERT INTO repository_outbox (issue_id, gitlab_link, github_link, source_binding, origin_link,
    github_app, github_project, project, delivery, kind, value, attempts, next_attempt)
SELECT issue_id, gitlab_link, github_link, source_binding, origin_link,
    github_app, github_project, project, delivery, kind, value, attempts, next_attempt
FROM gitlab_outbox ORDER BY id;
DROP TABLE gitlab_outbox;
-- Only the latest value of a field is written; every comment is.
CREATE UNIQUE INDEX repository_outbox_gitlab ON repository_outbox(kind, gitlab_link) WHERE kind <> 'comment';
CREATE UNIQUE INDEX repository_outbox_gitea ON repository_outbox(kind, gitea_link) WHERE kind <> 'comment';
CREATE INDEX repository_outbox_due ON repository_outbox(next_attempt, id);
CREATE INDEX repository_outbox_delivery ON repository_outbox(project, delivery);
CREATE INDEX repository_outbox_issue ON repository_outbox(issue_id, kind);
