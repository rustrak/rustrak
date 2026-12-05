-- Where the project's incoming envelopes are also sent: a Sentry DSN, so
-- someone trying Rustrak keeps their Sentry. NULL forwards nothing.
ALTER TABLE projects ADD COLUMN forward_dsn TEXT;
-- Off keeps the DSN and stops forwarding.
ALTER TABLE projects ADD COLUMN forward_enabled BOOLEAN NOT NULL DEFAULT TRUE;
