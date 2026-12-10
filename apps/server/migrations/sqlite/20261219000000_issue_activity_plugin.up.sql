-- The plugin a change was made through (`ctx.issues()`), beside the person
-- who asked for it, if anyone did.
ALTER TABLE issue_activity ADD COLUMN plugin_id VARCHAR(32);
