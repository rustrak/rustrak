-- One service account. A project signing key also defines the allowlist.
CREATE TABLE gitlab_connection (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    generation TEXT UNIQUE NOT NULL,
    web_url TEXT NOT NULL,
    access_token TEXT NOT NULL,
    bot_id BIGINT NOT NULL,
    username TEXT NOT NULL,
    issue_template TEXT NOT NULL DEFAULT '{}',
    last_webhook_at TIMESTAMPTZ
);

CREATE TABLE gitlab_projects (
    gitlab_project_id BIGINT PRIMARY KEY,
    generation TEXT NOT NULL REFERENCES gitlab_connection(generation) ON DELETE CASCADE,
    signing_token TEXT NOT NULL UNIQUE
);

CREATE TABLE gitlab_repositories (
    project_id INTEGER PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    gitlab_project_id BIGINT NOT NULL REFERENCES gitlab_projects(gitlab_project_id) ON DELETE CASCADE,
    binding TEXT UNIQUE NOT NULL,
    bound_at BIGINT NOT NULL,
    repo_full_name TEXT NOT NULL,
    default_branch TEXT NOT NULL,
    code_mappings TEXT NOT NULL,
    auto_create_issues BOOLEAN NOT NULL,
    auto_create_conditions TEXT NOT NULL,
    issue_template TEXT NOT NULL,
    codeowners TEXT,
    codeowners_synced_at TIMESTAMPTZ
);
CREATE INDEX gitlab_remote ON gitlab_repositories(gitlab_project_id);

-- A historical link survives disconnect. Only a current binding can sync.
CREATE TABLE gitlab_links (
    id SERIAL PRIMARY KEY,
    binding TEXT NOT NULL,
    issue_id UUID NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
    repo_full_name TEXT NOT NULL,
    number BIGINT NOT NULL,
    title TEXT NOT NULL,
    url TEXT NOT NULL,
    state TEXT NOT NULL,
    remote_updated_us BIGINT,
    created_at TIMESTAMPTZ NOT NULL,
    UNIQUE (binding, number, issue_id)
);
CREATE INDEX gitlab_link_issue ON gitlab_links(issue_id);

CREATE TABLE gitlab_commits (
    binding TEXT NOT NULL REFERENCES gitlab_repositories(binding) ON DELETE CASCADE,
    repo_full_name TEXT NOT NULL,
    sha TEXT NOT NULL,
    message TEXT NOT NULL,
    author_name TEXT NOT NULL,
    author_login TEXT,
    url TEXT NOT NULL,
    files TEXT NOT NULL,
    committed_at TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (binding, sha)
);
CREATE INDEX gitlab_commit_time ON gitlab_commits(binding, committed_at DESC);

-- Keep replay IDs for the signature window even across a reconnect.
CREATE TABLE gitlab_deliveries (
    gitlab_project_id BIGINT NOT NULL,
    delivery TEXT NOT NULL,
    sent_at BIGINT NOT NULL,
    PRIMARY KEY (gitlab_project_id, delivery)
);

CREATE INDEX gitlab_delivery_time ON gitlab_deliveries(sent_at);

CREATE TABLE gitlab_openings (
    binding TEXT NOT NULL REFERENCES gitlab_repositories(binding) ON DELETE CASCADE,
    issue_id UUID NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
    marker TEXT NOT NULL UNIQUE,
    PRIMARY KEY (binding, issue_id)
);

CREATE TABLE gitlab_notes (
    link_id INTEGER NOT NULL REFERENCES gitlab_links(id) ON DELETE CASCADE,
    note_id BIGINT NOT NULL,
    PRIMARY KEY (link_id, note_id)
);

ALTER TABLE users ADD COLUMN gitlab_login TEXT;
CREATE UNIQUE INDEX users_gitlab_login ON users(LOWER(gitlab_login));
