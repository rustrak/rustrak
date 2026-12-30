-- One service account. A project signing key also defines the allowlist.
CREATE TABLE gitlab_connection (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    generation TEXT UNIQUE NOT NULL,
    -- Changes on every administrative edit; the generation, only on a new connection.
    version TEXT NOT NULL,
    web_url TEXT NOT NULL,
    access_token TEXT NOT NULL,
    bot_id INTEGER NOT NULL,
    username TEXT NOT NULL,
    issue_template TEXT NOT NULL DEFAULT '{}',
    last_webhook_at TEXT
);

CREATE TABLE gitlab_projects (
    gitlab_project_id INTEGER PRIMARY KEY,
    generation TEXT NOT NULL REFERENCES gitlab_connection(generation) ON DELETE CASCADE,
    signing_token TEXT NOT NULL UNIQUE,
    full_name TEXT NOT NULL DEFAULT '',
    default_branch TEXT NOT NULL DEFAULT '',
    is_private BOOLEAN NOT NULL DEFAULT TRUE
);

CREATE TABLE gitlab_repositories (
    project_id INTEGER PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    gitlab_project_id INTEGER NOT NULL REFERENCES gitlab_projects(gitlab_project_id) ON DELETE CASCADE,
    binding TEXT UNIQUE NOT NULL,
    bound_at INTEGER NOT NULL,
    repo_full_name TEXT NOT NULL,
    default_branch TEXT NOT NULL,
    code_mappings TEXT NOT NULL,
    auto_create_issues BOOLEAN NOT NULL,
    auto_create_conditions TEXT NOT NULL,
    issue_template TEXT NOT NULL,
    codeowners TEXT,
    codeowners_synced_at TEXT
);
CREATE INDEX gitlab_remote ON gitlab_repositories(gitlab_project_id);

-- A historical link survives disconnect. Only a current binding can sync.
CREATE TABLE gitlab_links (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    binding TEXT NOT NULL,
    issue_id TEXT NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
    repo_full_name TEXT NOT NULL,
    number INTEGER NOT NULL,
    title TEXT NOT NULL,
    url TEXT NOT NULL,
    state TEXT NOT NULL,
    -- GitLab's clock, per field: an older delivery never undoes a newer one.
    title_updated_us INTEGER,
    state_updated_us INTEGER,
    assignee_updated_us INTEGER,
    created_at TEXT NOT NULL,
    UNIQUE (binding, number, issue_id)
);
CREATE INDEX gitlab_link_issue ON gitlab_links(issue_id);
CREATE INDEX gitlab_link_binding ON gitlab_links(binding, number);

CREATE TABLE gitlab_commits (
    binding TEXT NOT NULL REFERENCES gitlab_repositories(binding) ON DELETE CASCADE,
    repo_full_name TEXT NOT NULL,
    sha TEXT NOT NULL,
    message TEXT NOT NULL,
    author_name TEXT NOT NULL,
    author_login TEXT,
    url TEXT NOT NULL,
    files TEXT NOT NULL,
    committed_at TEXT NOT NULL,
    PRIMARY KEY (binding, sha)
);
CREATE INDEX gitlab_commit_time ON gitlab_commits(binding, committed_at DESC);

-- Keep replay IDs for the signature window even across a reconnect.
CREATE TABLE gitlab_deliveries (
    gitlab_project_id INTEGER NOT NULL,
    delivery TEXT NOT NULL,
    sent_at INTEGER NOT NULL,
    PRIMARY KEY (gitlab_project_id, delivery)
);

CREATE INDEX gitlab_delivery_time ON gitlab_deliveries(sent_at);

CREATE TABLE gitlab_openings (
    binding TEXT NOT NULL REFERENCES gitlab_repositories(binding) ON DELETE CASCADE,
    issue_id TEXT NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
    marker TEXT NOT NULL UNIQUE,
    -- NULL means a POST may have reached GitLab. Only a positive budget permits one.
    post_attempts_left INTEGER CHECK (post_attempts_left BETWEEN 1 AND 3),
    PRIMARY KEY (binding, issue_id)
);

CREATE TABLE gitlab_notes (
    link_id INTEGER NOT NULL REFERENCES gitlab_links(id) ON DELETE CASCADE,
    note_id INTEGER NOT NULL,
    PRIMARY KEY (link_id, note_id)
);

ALTER TABLE users ADD COLUMN gitlab_login TEXT;
CREATE UNIQUE INDEX users_gitlab_login ON users(LOWER(gitlab_login));

-- A cross-project link has a fresh binding scoped to both ends. Revoking
-- either end removes the route, never the issue link or its history.
CREATE TABLE gitlab_cross_targets (
    binding TEXT PRIMARY KEY NOT NULL,
    source_binding TEXT NOT NULL REFERENCES gitlab_repositories(binding) ON DELETE CASCADE,
    gitlab_project_id INTEGER NOT NULL REFERENCES gitlab_projects(gitlab_project_id) ON DELETE CASCADE,
    bound_at INTEGER NOT NULL,
    UNIQUE (source_binding, gitlab_project_id)
);
CREATE INDEX gitlab_cross_remote ON gitlab_cross_targets(gitlab_project_id);
CREATE VIEW gitlab_active_targets AS
    SELECT binding, binding AS source_binding, gitlab_project_id, bound_at
    FROM gitlab_repositories
    UNION ALL
    SELECT binding, source_binding, gitlab_project_id, bound_at
    FROM gitlab_cross_targets;

-- Never accept a retired key again while a captured signature can be valid.
CREATE TABLE gitlab_retired_keys (
    fingerprint TEXT PRIMARY KEY NOT NULL,
    expires_at INTEGER NOT NULL
);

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
    kind TEXT NOT NULL CHECK (kind IN ('backlink', 'comment', 'status', 'assignee')),
    value TEXT,
    project INTEGER,
    delivery TEXT,
    attempts INTEGER NOT NULL DEFAULT 0,
    next_attempt INTEGER NOT NULL DEFAULT 0,
    CHECK ((gitlab_link IS NULL) <> (github_link IS NULL)),
    UNIQUE (kind, github_link)
);
-- Only the latest value of a field is written; every comment is.
CREATE UNIQUE INDEX gitlab_outbox_target ON gitlab_outbox(kind, gitlab_link) WHERE kind <> 'comment';
CREATE INDEX gitlab_outbox_due ON gitlab_outbox(next_attempt, id);
CREATE INDEX gitlab_outbox_delivery ON gitlab_outbox(project, delivery);
CREATE INDEX gitlab_outbox_issue ON gitlab_outbox(issue_id, kind);
