-- issues.issue_type stays VARCHAR(32): the outage issues keep their type,
-- which would not fit back into 20 characters.
DROP TABLE uptime_checks;
DROP TABLE uptime_monitors;
