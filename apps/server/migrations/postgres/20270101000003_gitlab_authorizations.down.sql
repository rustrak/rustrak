DROP TABLE gitlab_retired_keys;
DROP INDEX gitlab_link_binding;
DROP VIEW gitlab_active_targets;
DROP TABLE gitlab_cross_targets;
ALTER TABLE gitlab_projects DROP COLUMN is_private;
ALTER TABLE gitlab_projects DROP COLUMN default_branch;
ALTER TABLE gitlab_projects DROP COLUMN full_name;
ALTER TABLE gitlab_connection DROP COLUMN version;
