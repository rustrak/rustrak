-- Version administrative edits separately from the account's lifetime.
ALTER TABLE gitlab_connection ADD COLUMN version TEXT NOT NULL DEFAULT '';
UPDATE gitlab_connection SET version=generation;
ALTER TABLE gitlab_projects ADD COLUMN full_name TEXT NOT NULL DEFAULT '';
ALTER TABLE gitlab_projects ADD COLUMN default_branch TEXT NOT NULL DEFAULT '';
ALTER TABLE gitlab_projects ADD COLUMN is_private BOOLEAN NOT NULL DEFAULT TRUE;
UPDATE gitlab_projects SET full_name=COALESCE((
    SELECT repo_full_name FROM gitlab_repositories r
    WHERE r.gitlab_project_id=gitlab_projects.gitlab_project_id
    ORDER BY bound_at DESC LIMIT 1
), '');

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
CREATE INDEX gitlab_link_binding ON gitlab_links(binding, number);

-- Never accept a retired key again while a captured signature can be valid.
CREATE TABLE gitlab_retired_keys (
    fingerprint TEXT PRIMARY KEY NOT NULL,
    expires_at INTEGER NOT NULL
);
