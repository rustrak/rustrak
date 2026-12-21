-- Sentry's "Data Scrubber" settings, on for every project as in Sentry.
-- The field lists are JSON arrays of strings.
ALTER TABLE projects ADD COLUMN scrub_data BOOLEAN NOT NULL DEFAULT TRUE;
ALTER TABLE projects ADD COLUMN scrub_defaults BOOLEAN NOT NULL DEFAULT TRUE;
ALTER TABLE projects ADD COLUMN sensitive_fields JSONB NOT NULL DEFAULT '[]';
ALTER TABLE projects ADD COLUMN safe_fields JSONB NOT NULL DEFAULT '[]';
