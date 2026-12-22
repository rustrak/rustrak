-- Sentry's Advanced Data Scrubbing (`relayPiiConfig`): rules and the
-- selectors they apply to, as Relay's JSON. NULL when there are none.
ALTER TABLE projects ADD COLUMN relay_pii_config TEXT;
