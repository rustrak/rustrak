-- Older servers reconcile all existing markers without another POST.
ALTER TABLE gitlab_openings DROP COLUMN post_attempts_left;
