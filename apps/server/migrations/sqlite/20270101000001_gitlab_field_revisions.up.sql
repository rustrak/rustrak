-- Existing links only have one known revision. Keep it as the initial
-- lower bound for each field, just like the REST snapshot on a new link.
ALTER TABLE gitlab_links RENAME COLUMN remote_updated_us TO title_updated_us;
ALTER TABLE gitlab_links ADD COLUMN state_updated_us INTEGER;
ALTER TABLE gitlab_links ADD COLUMN assignee_updated_us INTEGER;

UPDATE gitlab_links
SET state_updated_us = title_updated_us, assignee_updated_us = title_updated_us
WHERE title_updated_us IS NOT NULL;
