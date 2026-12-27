-- The old single revision must still reject previously applied changes.
ALTER TABLE gitlab_links RENAME COLUMN title_updated_us TO remote_updated_us;

UPDATE gitlab_links SET remote_updated_us = state_updated_us
WHERE remote_updated_us IS NULL OR remote_updated_us < state_updated_us;
UPDATE gitlab_links SET remote_updated_us = assignee_updated_us
WHERE remote_updated_us IS NULL OR remote_updated_us < assignee_updated_us;

ALTER TABLE gitlab_links DROP COLUMN state_updated_us;
ALTER TABLE gitlab_links DROP COLUMN assignee_updated_us;
